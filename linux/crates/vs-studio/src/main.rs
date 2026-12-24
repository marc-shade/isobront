//! VS Studio for Linux.

#[cfg(test)]
mod connected_test;
#[cfg(test)]
mod offline_test;

use clap::Parser;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};
use vs_engine::{Command, Control, Engine, Link as Status, State};
use vs_link::{Client, Desk, Link, LinkError, MikroAt, Options, SendError, Target, settings_file};
use vs_studio::{console::Console, theme};

const RETRY: Duration = Duration::from_secs(1);

#[derive(Parser)]
#[command(version, about = "Mixer and transport for the Roland VS-1680")]
struct Args {
    /// Show Tracker on the active VS Studio connection or open it in a new window.
    #[arg(long)]
    tracker: bool,
    /// Edit and play tracker audio without opening MIDI ports or the control socket.
    #[arg(long, conflicts_with_all=["port","pipes"])]
    offline: bool,
    /// MIDI interface to use, by part of its name. Without it, every interface is asked.
    #[arg(long)]
    port: Option<String>,
    /// Use the recorder model: its sending and its receiving pipe.
    #[arg(long, num_args = 2, value_names = ["FROM", "TO"], conflicts_with = "port")]
    pipes: Option<Vec<PathBuf>>,
}

/// A private sequencer for editing on a machine with no recorder attached.
struct Offline {
    engine: Mutex<Engine>,
    since: Instant,
    ctx: egui::Context,
}

impl Desk for Offline {
    fn state(&self) -> Arc<State> {
        let mut engine = self.engine.lock().unwrap();
        engine.poll(self.since.elapsed());
        engine.played();
        if let Some(due) = engine.next_due() {
            self.ctx.request_repaint_after(due.saturating_sub(self.since.elapsed()));
        }
        Arc::new(engine.state().clone())
    }

    fn send(&self, command: Command) -> Result<u64, SendError> {
        if !matches!(command, Command::Song(_)) {
            return Err(SendError::Refused(vs_engine::Refusal::NotConnected));
        }
        let number = self.engine.lock().unwrap().command(command, self.since.elapsed())?;
        self.ctx.request_repaint();
        Ok(number)
    }

    /// A strip can be chosen without a recorder. All else here needs one.
    fn control(&self, control: Control) -> Result<(), SendError> {
        if !matches!(control, Control::Select { .. }) {
            return Err(SendError::Refused(vs_engine::Refusal::NotConnected));
        }
        self.engine.lock().unwrap().control(control, self.since.elapsed())?;
        self.ctx.request_repaint();
        Ok(())
    }
}

/// Stands in for a connection that could not be made.
struct Failed(Arc<State>);

impl Desk for Failed {
    fn state(&self) -> Arc<State> {
        self.0.clone()
    }
    fn send(&self, _: Command) -> Result<u64, SendError> {
        Err(SendError::Disconnected(self.0.notice.clone()))
    }
}

impl Failed {
    fn new(why: &str) -> Box<Self> {
        let mut engine = Engine::new(0x10);
        engine.lost(why);
        Box::new(Self(Arc::new(engine.state().clone())))
    }
}

enum Connection {
    Offline(Box<Offline>),
    Owner(Link),
    Shared(Box<dyn Desk>),
}

impl std::ops::Deref for Connection {
    type Target = dyn Desk;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Offline(offline) => &**offline,
            Self::Owner(link) => link,
            Self::Shared(desk) => &**desk,
        }
    }
}

struct App {
    console: Console,
    desk: Connection,
    target: Target,
    next: Option<Receiver<Result<Connection, LinkError>>>,
    /// Where the Maschine Mikro is, for each connection that this window owns.
    mikro: Option<Box<dyn FnMut() -> MikroAt>>,
}

impl App {
    fn new(ctx: &egui::Context, target: Target, offline: bool, tracker: bool) -> Self {
        let next = (!offline).then(|| reconnect(ctx, &target, Duration::ZERO, true));
        let desk = if offline {
            let mut engine = Engine::new(0x10);
            engine.lost("Offline. Choose a song and output in Tracker (8).");
            Connection::Offline(Box::new(Offline {
                engine: Mutex::new(engine),
                since: Instant::now(),
                ctx: ctx.clone(),
            }))
        } else {
            Connection::Shared(Failed::new("Connecting."))
        };
        let mut console = if offline { Console::offline_tracker() } else { Console::default() };
        if tracker && !offline {
            console.show_tracker();
        }
        console.wake(ctx);
        Self { console, desk, target, next, mikro: None }
    }

    /// Every other desk than the first comes through here.
    fn replace(&mut self, desk: Connection) {
        self.desk = desk;
        self.console.desk_replaced();
    }

    fn update_connection(&mut self, ctx: &egui::Context) {
        if self.next.is_none() && self.console.request_connection() {
            // A shared connection already has a song. Never replace it with
            // the offline song or discard an editor when the lock is busy.
            self.next = Some(reconnect(ctx, &self.target, Duration::ZERO, false));
        }
        if let Some(pending) = &self.next {
            let opened = match pending.try_recv() {
                Ok(opened) => opened,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err(LinkError::Midi("Connection worker ended.".into())),
            };
            self.next = None;
            if let Connection::Offline(editor) = &self.desk {
                let result = match opened {
                    Ok(Connection::Owner(link)) => {
                        let mut engine = editor.engine.lock().unwrap();
                        let result = link.import_editor(&mut engine);
                        drop(engine);
                        result.map(|()| self.replace(Connection::Owner(link))).map_err(|e| e.to_string())
                    }
                    Err(LinkError::InUse) => Err(
                        "The VS is already in use. Save in Arrange (6) and open the song in the connected Tracker (8).".into()
                    ),
                    Err(e) => Err(e.to_string()),
                    Ok(_) => unreachable!("offline connection requested ownership"),
                };
                self.console.connection_result(result);
            } else {
                self.replace(opened.unwrap_or_else(|e| Connection::Shared(Failed::new(&e.to_string()))));
            }
            if let (Connection::Owner(link), Some(mikro)) = (&self.desk, &mut self.mikro) {
                link.use_mikro(mikro());
            }
        }
        match &self.desk {
            Connection::Shared(desk) if desk.state().link == Status::Lost => {
                self.next = Some(reconnect(ctx, &self.target, RETRY, true));
            }
            Connection::Owner(link) if link.take_tracker_request() => {
                self.console.show_tracker();
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            _ => {}
        }
    }
}

fn reconnect(
    ctx: &egui::Context,
    target: &Target,
    after: Duration,
    share: bool,
) -> Receiver<Result<Connection, LinkError>> {
    let (done, next) = mpsc::channel();
    let (ctx, target) = (ctx.clone(), target.clone());
    thread::spawn(move || {
        thread::sleep(after);
        // This fails only when the window has closed.
        let _ = done.send(connect(&ctx, target, share));
        ctx.request_repaint();
    });
    next
}

fn connect(ctx: &egui::Context, target: Target, share: bool) -> Result<Connection, LinkError> {
    let repaint = || {
        let ctx = ctx.clone();
        move || ctx.request_repaint()
    };
    let options = Options {
        target,
        runtime_dir: None,
        settings: settings_file(),
        on_change: Some(Box::new(repaint())),
    };
    match Link::start(options) {
        Ok(link) => Ok(Connection::Owner(link)),
        Err(LinkError::InUse) if share => match Client::connect(None, Some(Box::new(repaint())))? {
            Some(client) => Ok(Connection::Shared(Box::new(client))),
            None => Err(LinkError::InUse),
        },
        Err(e) => Err(e),
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.update_connection(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.console.ui(ui, &*self.desk);
    }
}

fn main() -> eframe::Result {
    let args = Args::parse();
    let target = match (args.port, args.pipes.as_deref()) {
        (Some(name), _) => Target::Named(name),
        (_, Some([rx, tx])) => Target::Pipes { rx: rx.clone(), tx: tx.clone() },
        _ => Target::Auto,
    };
    // The connected desktop action should use the MIDI owner's clock.
    // A command line owner or older build may have no window to present.
    if args.tracker
        && !args.offline
        && matches!(target, Target::Auto)
        && let Ok(Some(client)) = Client::connect(None, None)
    {
        match client.show_tracker() {
            Ok(true) => return Ok(()),
            Ok(false) => eprintln!("The MIDI owner has no Tracker window. Opening shared controls."),
            Err(why) => eprintln!("Could not show the owner's Tracker. {why}"),
        }
    }
    let viewport = egui::ViewportBuilder::default()
        .with_title("VS Studio")
        .with_app_id("vs-studio")
        .with_inner_size([1600.0, 900.0])
        .with_min_inner_size([900.0, 460.0]);
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        "vs-studio",
        options,
        Box::new(|cc| {
            theme::install(&cc.egui_ctx);
            let mut app = App::new(&cc.egui_ctx, target, args.offline, args.tracker);
            app.mikro = Some(Box::new(|| MikroAt::Usb));
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use vs_engine::Refusal;
    use vs_proto::Strip;

    /// The mixer's arrow keys choose a strip in the window without a
    /// recorder too. Nothing else there is said to a recorder.
    #[test]
    fn offline_a_strip_is_chosen_and_nothing_else_is_asked() {
        let mut engine = Engine::new(0x10);
        engine.lost("Offline.");
        let desk =
            Offline { engine: Mutex::new(engine), since: Instant::now(), ctx: egui::Context::default() };
        let before = desk.state().chosen;
        desk.control(Control::Select { strip: Strip::Track(4) }).unwrap();
        let state = desk.state();
        assert_eq!((state.selected, state.chosen), (Strip::Track(4), before + 1));
        let others = [
            Control::Ask,
            Control::Start { question: 1, tracks: 1 },
            Control::Close { question: 1 },
            Control::Mikro { on: true },
        ];
        for control in others {
            let refused = desk.control(control);
            assert!(matches!(refused, Err(SendError::Refused(Refusal::NotConnected))), "{control:?}");
        }
        let after = desk.state();
        assert_eq!((&after.question, after.mikro.on, after.chosen), (&None, state.mikro.on, state.chosen));
    }
}
