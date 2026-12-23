//! The board pane: a kanban board over its Markdown file. A card can be handed to an agent, which works on it in a tab
//! of its own.

use std::path::PathBuf;
use std::time::Duration;

use casterm_paper::board::{Board, Card, Column};
use casterm_proto::Request;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, button::*, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::window::hub::{Hub, HubEvent};
use crate::window::theme::ActiveTones;
use crate::window::tiles::DragLabel;

pub struct BoardPane {
    path: PathBuf,
    hub: Entity<Hub>,
    board: Board,
    /// The card being written, by column and place, with its text.
    editing: Option<((usize, usize), Entity<TextareaState>, Subscription)>,
    /// The column whose new card is being named.
    adding: Option<(usize, Entity<InputState>, Subscription)>,
    focus: FocusHandle,
    _watch: Task<()>,
}

#[derive(Clone)]
struct DraggedCard {
    from: (usize, usize),
    title: SharedString,
}

impl BoardPane {
    pub fn new(path: PathBuf, hub: Entity<Hub>, cx: &mut Context<Self>) -> Self {
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let (this, file) = (cx.entity().downgrade(), path.clone());
        let watch = crate::watch::watch(vec![path.clone()], Duration::from_millis(60), cx, move |changed, cx| {
            if changed.contains(&file) {
                let _ = this.update(cx, |this, cx| this.load(cx));
            }
        });
        let mut pane = Self {
            path,
            hub,
            board: Board::default(),
            editing: None,
            adding: None,
            focus: cx.focus_handle(),
            _watch: watch,
        };
        pane.load(cx);
        pane
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        match Board::load(&self.path) {
            Ok(board) => self.board = board,
            Err(error) => self.hub.update(cx, |_, cx| cx.emit(HubEvent::Failed(format!("{error:#}")))),
        }
        cx.notify();
    }

    /// Changes the board as it is in its file now, so nothing an agent wrote meanwhile is lost.
    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Board)) {
        self.load(cx);
        change(&mut self.board);
        if let Err(error) = self.board.save(&self.path) {
            self.hub.update(cx, |_, cx| cx.emit(HubEvent::Failed(format!("{error:#}"))));
        }
        cx.notify();
    }

    fn add(&mut self, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("What needs doing?"));
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, move |this, input, event, window, cx| match event {
            InputEvent::PressEnter { .. } => {
                let text = input.read(cx).value().trim().to_owned();
                if text.is_empty() {
                    this.adding = None;
                    return cx.notify();
                }
                this.change(cx, |board| {
                    if let Some(column) = board.columns.get_mut(column) {
                        column.cards.push(Card { done: false, text });
                    }
                });
                // Ready for the next one.
                input.update(cx, |input, cx| input.set_value("", window, cx));
            }
            InputEvent::Blur => {
                this.adding = None;
                cx.notify();
            }
            _ => {}
        });
        self.adding = Some((column, input, events));
        cx.notify();
    }

    fn edit(&mut self, place: (usize, usize), window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.board.columns.get(place.0).and_then(|column| column.cards.get(place.1)) else { return };
        let (text, old) = (card.text.clone(), card.text.clone());
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 12).default_value(text));
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, move |this, input, event, _, cx| {
            if matches!(event, InputEvent::Blur) {
                let text = input.read(cx).value().trim().to_owned();
                this.editing = None;
                this.change(cx, |board| {
                    // Where the card is now, if it moved while it was written.
                    let cards = board.columns.iter_mut().flat_map(|column| &mut column.cards);
                    if let Some(card) = cards.into_iter().find(|card| card.text == old).filter(|_| !text.is_empty()) {
                        card.text = text;
                    }
                });
            }
        });
        self.editing = Some((place, input, events));
        cx.notify();
    }

    fn hand_to_agent(&self, card: &Card, worktree: bool, cx: &mut Context<Self>) {
        let slug: String =
            card.title().to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let slug = slug.split('-').filter(|part| !part.is_empty()).take(6).collect::<Vec<_>>().join("-");
        let request = Request::NewAgent {
            agent: None,
            prompt: Some(card.text.clone()),
            cwd: None,
            worktree: worktree.then_some(slug),
            background: false,
        };
        self.hub.update(cx, |hub, cx| hub.request(request, cx));
    }

    fn render_column(&self, index: usize, column: &Column, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let cards: Vec<AnyElement> =
            column.cards.iter().enumerate().map(|(place, card)| self.render_card((index, place), card, cx)).collect();
        let count = cards.len();
        let adding = self.adding.as_ref().filter(|(column, ..)| *column == index).map(|(_, input, _)| input.clone());
        v_flex()
            .id(("column", index))
            .flex_none()
            .w(px(264.0))
            .h_full()
            .gap_2()
            .child(
                h_flex()
                    .px_1()
                    .gap_2()
                    .child(div().font_weight(FontWeight::MEDIUM).child(column.name.clone()))
                    .child(div().text_xs().text_color(cx.tones().faint).child(count.to_string()))
                    .child(div().flex_1())
                    .child(
                        Button::new(("add", index))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::Plus))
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

    fn render_card(&self, place: (usize, usize), card: &Card, cx: &mut Context<Self>) -> AnyElement {
        if let Some((_, input, _)) = self.editing.as_ref().filter(|(editing, ..)| *editing == place) {
            return Textarea::new(input).into_any_element();
        }
        let title: SharedString = card.title().to_owned().into();
        let details = card.details().trim().to_owned();
        let (view, own) = (cx.entity(), card.clone());
        v_flex()
            .id(SharedString::from(format!("card-{}-{}", place.0, place.1)))
            .p_3()
            .gap_1()
            .rounded(cx.theme().radius_lg)
            .bg(cx.tones().raised)
            .border_1()
            .border_color(cx.theme().border)
            .cursor_pointer()
            .hover(|it| it.border_color(cx.tones().faint))
            .when(card.done, |it| it.text_color(cx.theme().muted_foreground))
            .child(div().when(card.done, |it| it.line_through()).child(title.clone()))
            .when(!details.is_empty(), |it| {
                it.child(div().text_xs().line_clamp(4).text_color(cx.theme().muted_foreground).child(details))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.edit(place, window, cx)))
            .on_drag(DraggedCard { from: place, title }, |dragged, _, _, cx| {
                cx.new(|_| DragLabel(dragged.title.clone()))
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
                        view.update(cx, |this, cx| {
                            this.hand_to_agent(&card, worktree, cx);
                            // Work on it has begun.
                            if this.board.columns.len() > 2 && place.0 == 0 {
                                this.change(cx, |board| board.move_card(place, (1, usize::MAX)));
                            }
                        });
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
            .size_full()
            .items_start()
            .overflow_x_scroll()
            .p_4()
            .gap_4()
            .children(columns)
    }
}
