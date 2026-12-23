//! The board pane: a kanban board over its Markdown file. A card can be handed to an agent, which works on it in a tab
//! of its own.

use std::path::PathBuf;
use std::time::Duration;

use casterm_paper::board::{Board, Card, Column};
use casterm_proto::Request;
use casterm_proto::request::NewAgent;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::ui::{DragLabel, icon_button};
use crate::window::hub::{fail, request};
use crate::window::theme::ActiveTones;

pub struct BoardPane {
    path: PathBuf,
    board: Board,
    editing: Option<Editing>,
    /// The column whose new card is being written.
    adding: Option<(usize, Entity<InputState>, Subscription)>,
    focus: FocusHandle,
    _watch: Task<()>,
    _quits: Subscription,
}

/// A card that is being written.
struct Editing {
    place: (usize, usize),
    /// What it said before, by which it is found again if it moved meanwhile.
    old: String,
    input: Entity<TextareaState>,
    _events: Subscription,
}

#[derive(Clone)]
struct DraggedCard {
    from: (usize, usize),
    title: SharedString,
}

const SETTLES: Duration = Duration::from_millis(60);

impl BoardPane {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        // Watched from the start, so its folder must be there.
        let _ = path.parent().map(std::fs::create_dir_all);
        let this = cx.weak_entity();
        let watch = crate::watch::file(&path, SETTLES, cx, move |cx| {
            let _ = this.update(cx, |this, cx| this.load(cx));
        });
        let mut pane = Self {
            path,
            board: Board::default(),
            editing: None,
            adding: None,
            focus: cx.focus_handle(),
            _watch: watch,
            _quits: cx.on_app_quit(|this, cx| {
                this.finish(cx);
                async {}
            }),
        };
        pane.load(cx);
        pane
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        match Board::load(&self.path) {
            Ok(board) => self.board = board,
            Err(error) => fail(format!("{error:#}"), cx),
        }
        cx.notify();
    }

    /// Changes the board as it is in its file now, so nothing an agent wrote meanwhile is lost.
    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Board)) {
        let changed = Board::load(&self.path).and_then(|mut board| {
            change(&mut board);
            board.save(&self.path)?;
            Ok(board)
        });
        match changed {
            Ok(board) => self.board = board,
            Err(error) => fail(format!("{error:#}"), cx),
        }
        cx.notify();
    }

    fn add(&mut self, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("What needs doing?"));
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, move |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => {
                let more = this.adding.as_ref().is_some_and(|(_, input, _)| !input.read(cx).value().trim().is_empty());
                this.finish(cx);
                if more {
                    this.add(column, window, cx);
                }
            }
            // The window loses the focus too, as while something is copied from another app.
            InputEvent::Blur if window.is_window_active() => this.finish(cx),
            _ => {}
        });
        self.adding = Some((column, input, events));
        cx.notify();
    }

    fn edit(&mut self, place: (usize, usize), window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.board.columns.get(place.0).and_then(|column| column.cards.get(place.1)) else { return };
        let old = card.text.clone();
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 12).default_value(old.clone()));
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { secondary: true, .. } => this.finish(cx),
            InputEvent::Blur if window.is_window_active() => this.finish(cx),
            _ => {}
        });
        self.editing = Some(Editing { place, old, input, _events: events });
        cx.notify();
    }

    /// Keeps what was written, on a card or for a new one.
    pub fn finish(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if let Some((column, input, _)) = self.adding.take() {
            let text = input.read(cx).value().trim().to_owned();
            if !text.is_empty() {
                self.change(cx, |board| {
                    if let Some(column) = board.columns.get_mut(column) {
                        column.cards.push(Card { done: false, text });
                    }
                });
            }
        }
        if let Some(Editing { old, input, .. }) = self.editing.take() {
            let text = input.read(cx).value().trim().to_owned();
            if !text.is_empty() && text != old {
                self.change(cx, |board| {
                    let mut cards = board.columns.iter_mut().flat_map(|column| &mut column.cards);
                    if let Some(card) = cards.find(|card| card.text == old) {
                        card.text = text;
                    }
                });
            }
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" && (self.adding.is_some() || self.editing.is_some()) {
            // A card that was only begun is given up; one that was there keeps what was written on it.
            self.adding = None;
            self.finish(cx);
            self.focus.focus(window, cx);
        }
    }

    fn render_column(&self, index: usize, column: &Column, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let cards: Vec<AnyElement> =
            column.cards.iter().enumerate().map(|(place, card)| self.render_card((index, place), card, cx)).collect();
        let count = cards.len();
        let adding = self.adding.as_ref().filter(|(column, ..)| *column == index).map(|(_, input, _)| input.clone());
        v_flex()
            .id(("column", index))
            .flex_1()
            .min_w(px(190.0))
            .max_w(px(340.0))
            .h_full()
            .gap_2()
            .child(
                h_flex()
                    .px_1()
                    .gap_2()
                    .child(div().font_weight(FontWeight::MEDIUM).child(column.name.clone()))
                    .child(div().text_xs().text_color(cx.tones().ink.faint).child(count.to_string()))
                    .child(div().flex_1())
                    .child(
                        icon_button("add", IconName::Plus, "Add a card")
                            .on_click(cx.listener(move |this, _, window, cx| this.add(index, window, cx))),
                    ),
            )
            .child(
                v_flex()
                    .id(("cards", index))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap_2()
                    .p_1()
                    .rounded(cx.theme().radius_lg)
                    .drag_over::<DraggedCard>(|column, _, _, cx| column.bg(cx.theme().drop_target))
                    .on_drop(cx.listener(move |this, dragged: &DraggedCard, _, cx| {
                        let from = dragged.from;
                        this.change(cx, |board| board.move_card(from, (index, usize::MAX)));
                    }))
                    .children(cards)
                    .children(adding.map(|input| Input::new(&input).small())),
            )
    }

    /// Hands a card to an agent, which begins to work on it.
    fn hand_over(&mut self, place: (usize, usize), card: &Card, worktree: bool, cx: &mut Context<Self>) {
        hand_to_agent(card, worktree, cx);
        if self.board.columns.len() > 2 && place.0 == 0 {
            self.change(cx, |board| board.move_card(place, (1, usize::MAX)));
        }
    }

    fn render_card(&self, place: (usize, usize), card: &Card, cx: &mut Context<Self>) -> AnyElement {
        if let Some(editing) = self.editing.as_ref().filter(|editing| editing.place == place) {
            return Textarea::new(&editing.input).into_any_element();
        }
        let title: SharedString = card.title().to_owned().into();
        let details = card.details().trim().to_owned();
        let (view, own, tones) = (cx.entity(), card.clone(), *cx.tones());
        v_flex()
            .id(SharedString::from(format!("card-{}-{}", place.0, place.1)))
            .group("card")
            .px(px(12.0))
            .py(px(10.0))
            .gap_1()
            .rounded(px(10.0))
            .bg(tones.card)
            .hover(|it| it.bg(tones.card.blend(tones.hover)))
            .when(card.done, |it| it.text_color(cx.theme().muted_foreground))
            .child(TextView::markdown("title", title.clone()))
            .when(!details.is_empty(), |it| {
                let details = TextView::markdown("details", details);
                let color = tones.ink.soft;
                it.child(div().text_xs().max_h(px(72.0)).overflow_hidden().text_color(color).child(details))
            })
            // Work that has not begun can be handed over.
            .when(place.0 == 0 && self.board.columns.len() > 2, |it| {
                let (this, card) = (cx.entity(), card.clone());
                it.child(
                    h_flex()
                        .id("hand")
                        .h_0()
                        .overflow_hidden()
                        .gap(px(6.0))
                        .text_size(px(12.0))
                        .text_color(tones.ink.soft)
                        .group_hover("card", |hand| hand.h(px(22.0)).mt_1())
                        .hover(|hand| hand.text_color(tones.ink.text))
                        .child(Icon::new(IconName::Bot).size(px(13.0)))
                        .child("Hand to an agent")
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            this.update(cx, |this, cx| this.hand_over(place, &card, false, cx));
                        }),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| this.edit(place, window, cx)))
            .on_drag(DraggedCard { from: place, title }, |dragged, _, _, cx| {
                cx.new(|_| DragLabel::new(dragged.title.clone()))
            })
            .drag_over::<DraggedCard>(|card, _, _, cx| card.border_t_2().border_color(cx.theme().primary))
            .on_drop(cx.listener(move |this, dragged: &DraggedCard, _, cx| {
                let from = dragged.from;
                cx.stop_propagation();
                this.change(cx, |board| board.move_card(from, place));
            }))
            .context_menu(move |menu, _, _| {
                let hand = |worktree: bool| {
                    let (view, card) = (view.clone(), own.clone());
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        view.update(cx, |this, cx| this.hand_over(place, &card, worktree, cx));
                    }
                };
                let delete = view.clone();
                menu.item(PopupMenuItem::new("Hand to an agent").on_click(hand(false)))
                    .item(PopupMenuItem::new("Hand to an agent in a new worktree").on_click(hand(true)))
                    .separator()
                    .item(PopupMenuItem::new("Delete").on_click(move |_, _, cx| {
                        delete.update(cx, |this, cx| {
                            this.change(cx, |board| {
                                let cards = board.columns.get_mut(place.0).map(|column| &mut column.cards);
                                if let Some(cards) = cards.filter(|cards| place.1 < cards.len()) {
                                    cards.remove(place.1);
                                }
                            });
                        });
                    }))
            })
            .into_any_element()
    }
}

/// Starts an agent on a card, in a worktree named after it if asked.
fn hand_to_agent(card: &Card, worktree: bool, cx: &mut App) {
    let title = card.title().to_lowercase();
    let words = title.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).take(6);
    let branch = words.collect::<Vec<_>>().join("-");
    let agent =
        NewAgent { prompt: Some(card.text.clone()), worktree: worktree.then_some(branch), ..NewAgent::default() };
    request(Request::NewAgent(agent), cx);
}

impl Focusable for BoardPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for BoardPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let columns: Vec<_> = self
            .board
            .columns
            .iter()
            .enumerate()
            .map(|(index, column)| self.render_column(index, column, cx))
            .collect();
        h_flex()
            .id("board")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .items_start()
            .overflow_x_scroll()
            .p(px(14.0))
            .gap(px(14.0))
            .children(columns)
    }
}
