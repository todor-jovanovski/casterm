//! What a program asks of its terminal besides drawing: answers, titles, notifications and its status.

use libghostty_vt::Terminal;
use libghostty_vt::effect::{self, *};
use libghostty_vt::report::{ColorScheme, SizeReportSize};

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Bytes the program waits for, as the answer to a query.
    Reply(Vec<u8>),
    Title(String),
    /// The shell's folder (OSC 7).
    Cwd(String),
    Bell,
    Notification {
        title: String,
        body: String,
    },
    /// Text for the clipboard (OSC 52).
    Clipboard(String),
    /// What the program says it is doing (OSC 7501); `None` as it takes that back.
    Status(Option<Status>),
    /// Progress in percent (OSC 9;4); `None` as it ends.
    Progress(Option<u8>),
    /// The shell shows its prompt, after a command that ended with this code (OSC 133).
    CommandEnded(Option<i32>),
    CommandStarted,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub state: StatusState,
    pub app: String,
    pub message: String,
    pub progress: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusState {
    Idle,
    Working,
    Blocked,
    Done,
    Failed,
}

/// Collects effects while the engine reads output; the engine hands them out afterwards.
#[derive(Default)]
pub(crate) struct Collector {
    pub effects: Vec<Effect>,
    pub cell: (u32, u32),
    pub dark: bool,
}

pub(crate) fn register(terminal: &mut Terminal<'static>, collector: Collector) -> libghostty_vt::error::Result<()> {
    terminal
        .register_effects(collector)?
        .with_on_pty_write()?
        .with_on_bell()?
        .with_on_title_changed()?
        .with_on_pwd_changed()?
        .with_on_size()?
        .with_on_color_scheme()?
        .with_on_device_attributes()?
        .with_on_xtversion()?
        .with_on_clipboard_write()?
        .with_on_desktop_notification()?
        .with_on_progress_report()?
        .with_on_program_status()?
        .with_on_semantic_prompt()?;
    Ok(())
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

impl OnPtyWrite for Collector {
    fn on_pty_write(&mut self, _: &Terminal<'_>, data: &[u8]) {
        // A query's answer comes in pieces, which the program must read as one.
        if let Some(Effect::Reply(reply)) = self.effects.last_mut() {
            reply.extend_from_slice(data);
        } else {
            self.effects.push(Effect::Reply(data.to_vec()));
        }
    }
}

impl OnBell for Collector {
    fn on_bell(&mut self, _: &Terminal<'_>) {
        self.effects.push(Effect::Bell);
    }
}

impl OnTitleChanged for Collector {
    fn on_title_changed(&mut self, terminal: &Terminal<'_>) {
        self.effects.push(Effect::Title(terminal.title().map(text).unwrap_or_default()));
    }
}

impl OnPwdChanged for Collector {
    fn on_pwd_changed(&mut self, terminal: &Terminal<'_>) {
        self.effects.push(Effect::Cwd(terminal.pwd().map(text).unwrap_or_default()));
    }
}

impl OnSize for Collector {
    fn on_size(&mut self, terminal: &Terminal<'_>) -> Option<SizeReportSize> {
        Some(SizeReportSize {
            rows: terminal.rows().ok()?,
            columns: terminal.cols().ok()?,
            cell_width: self.cell.0,
            cell_height: self.cell.1,
        })
    }
}

impl OnColorScheme for Collector {
    fn on_color_scheme(&mut self, _: &Terminal<'_>) -> Option<ColorScheme> {
        Some(if self.dark { ColorScheme::Dark } else { ColorScheme::Light })
    }
}

impl OnDeviceAttributes for Collector {
    fn on_device_attributes(&mut self, _: &Terminal<'_>) -> Option<DeviceAttributes> {
        Some(DeviceAttributes {
            primary: PrimaryDeviceAttributes::new(
                ConformanceLevel::VT220,
                &[DeviceAttributeFeature::ANSI_COLOR, DeviceAttributeFeature::CLIPBOARD],
            ),
            secondary: SecondaryDeviceAttributes {
                device_type: DeviceType::VT220,
                firmware_version: 10,
                rom_cartridge: 0,
            },
            tertiary: TertiaryDeviceAttributes::default(),
        })
    }
}

impl OnXtversion for Collector {
    fn on_xtversion<'t>(&mut self, _: &'t Terminal<'_>) -> Option<&'t [u8]> {
        Some(concat!("casterm ", env!("CARGO_PKG_VERSION")).as_bytes())
    }
}

impl OnClipboardWrite for Collector {
    fn on_clipboard_write<'t>(&mut self, _: &'t Terminal<'_>, write: ClipboardWrite<'t>) -> Replied {
        let plain = write.contents().find(|content| content.mime.starts_with(b"text/plain"));
        if let Some(content) = plain {
            self.effects.push(Effect::Clipboard(text(content.data)));
        }
        write.reply(Ok(())).finish()
    }
}

impl OnDesktopNotification for Collector {
    fn on_desktop_notification<'t>(&mut self, _: &'t Terminal<'_>, notification: DesktopNotification<'t>) {
        self.effects.push(Effect::Notification { title: text(notification.title()), body: text(notification.body()) });
    }
}

impl OnProgressReport for Collector {
    fn on_progress_report<'t>(&mut self, _: &'t Terminal<'_>, report: ProgressReport<'t>) {
        let running = !matches!(report.state(), Ok(effect::ProgressState::Remove) | Err(_));
        self.effects.push(Effect::Progress(running.then(|| report.progress().unwrap_or(0))));
    }
}

impl OnProgramStatus for Collector {
    fn on_program_status<'t>(&mut self, _: &'t Terminal<'_>, report: ProgramStatus<'t>) {
        let state = match report.state() {
            Ok(ProgramStatusState::Idle) => StatusState::Idle,
            Ok(ProgramStatusState::Working) => StatusState::Working,
            Ok(ProgramStatusState::Blocked) => StatusState::Blocked,
            Ok(ProgramStatusState::Done) => StatusState::Done,
            Ok(ProgramStatusState::Error) => StatusState::Failed,
            Ok(ProgramStatusState::Clear) => return self.effects.push(Effect::Status(None)),
            _ => return,
        };
        let title = text(report.title());
        let message = text(report.message());
        self.effects.push(Effect::Status(Some(Status {
            state,
            app: text(report.app()),
            message: if message.is_empty() { title } else { message },
            progress: report.progress(),
        })));
    }
}

impl OnSemanticPrompt for Collector {
    fn on_semantic_prompt<'t>(&mut self, _: &'t Terminal<'_>, prompt: SemanticPrompt<'t>) {
        match prompt.kind() {
            Ok(SemanticPromptKind::OutputStart) => self.effects.push(Effect::CommandStarted),
            Ok(SemanticPromptKind::CommandEnd) => self.effects.push(Effect::CommandEnded(prompt.exit_code())),
            _ => {}
        }
    }
}
