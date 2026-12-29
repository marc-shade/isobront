//! VS Studio for Linux.

#[cfg(test)]
mod connected_test;
#[cfg(test)]
mod offline_test;
#[cfg(test)]
mod pads_test;

use clap::Parser;
use isobront::{
    console::{Console, Offline},
    theme,
};
use isobront_engine::{Command, Engine, Link as Status, State};
use isobront_link::{
    Client, Desk, Kept, Link, LinkError, MikroAt, Options, SendError, Target, settings_file,
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::Duration,
};
#[cfg(test)]
use std::{sync::Mutex, time::Instant};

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
    /// Where the Maschine Mikro is, for each desk that this window owns.
    mikro: Option<Box<dyn FnMut() -> MikroAt>>,
}

impl App {
    fn new(ctx: &egui::Context, target: Target, offline: bool, tracker: bool) -> Self {
        let next = (!offline).then(|| reconnect(ctx, &target, Duration::ZERO, true));
        let desk = if offline {
            Connection::Offline(Box::new(Offline::new(ctx)))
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

    /// The sound output is as it was chosen the last time, and is kept at
    /// `kept` for each desk.
    fn keep(&mut self, ctx: &egui::Context, kept: Option<&Kept>) {
        if let Some(kept) = kept {
            self.console.keep_output(ctx, kept.clone());
        }
    }

    /// For the offline desk now, which keeps its choices at `kept`, and for
    /// each link that comes later.
    fn use_mikro(&mut self, mut mikro: Box<dyn FnMut() -> MikroAt>, kept: Option<Kept>) {
        if let Connection::Offline(desk) = &mut self.desk {
            desk.use_mikro(mikro(), Some(self.console.sounds()), kept);
        }
        self.mikro = Some(mikro);
    }

    /// Every other desk than the first comes through here.
    fn replace(&mut self, desk: Connection) {
        let before = std::mem::replace(&mut self.desk, desk);
        if let (Connection::Offline(before), Connection::Owner(link)) = (before, &self.desk) {
            before.leave(link);
        }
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
                        let result = editor.give(&link);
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
                // First, so that the Mikro is opened once.
                link.use_sounds(self.console.sounds());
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
        .with_app_id("isobront")
        .with_inner_size([1600.0, 900.0])
        .with_min_inner_size([900.0, 460.0]);
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        "isobront",
        options,
        Box::new(|cc| {
            theme::install(&cc.egui_ctx);
            let mut app = App::new(&cc.egui_ctx, target, args.offline, args.tracker);
            let kept = settings_file().map(|settings| Kept { settings, runtime_dir: None });
            app.keep(&cc.egui_ctx, kept.as_ref());
            app.use_mikro(Box::new(|| MikroAt::Usb), kept);
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use isobront::gamepad::{Axes, Gamepad, Pad};
    use isobront_engine::{Control, MikroMode, Refusal};
    use isobront_link::JoyFile;
    use isobront_proto::Strip;
    use std::{
        fs,
        sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    /// The program without a recorder. All that it reads is in this folder,
    /// and it looks for no output and no gamepad.
    fn offline(dir: &std::path::Path) -> App {
        let pad =
            Gamepad::new(Pad::at(dir.join("pad"), Axes::default()), Ok(JoyFile::at(dir.join("joymap.cfg"))));
        App {
            console: Console::new(pad),
            desk: Connection::Offline(Box::new(Offline::new(&egui::Context::default()))),
            target: Target::Auto,
            next: None,
            mikro: None,
        }
    }

    /// The mixer's arrow keys choose a strip in the window without a
    /// recorder too. Nothing else there is said to a recorder.
    #[test]
    fn offline_a_strip_is_chosen_and_nothing_else_is_asked() {
        let desk = Offline::new(&egui::Context::default());
        let before = desk.state().chosen;
        desk.control(Control::Select { strip: Strip::Track(4) }).unwrap();
        let state = desk.state();
        assert_eq!((state.selected, state.chosen), (Strip::Track(4), before + 1));
        let others =
            [Control::Ask, Control::Start { question: 1, tracks: 1 }, Control::Close { question: 1 }];
        for control in others {
            let refused = desk.control(control);
            assert!(matches!(refused, Err(SendError::Refused(Refusal::NotConnected))), "{control:?}");
        }
        let after = desk.state();
        assert_eq!((&after.question, after.mikro.on, after.chosen), (&None, state.mikro.on, state.chosen));
    }

    /// The user switched the Mikro off the last time, in whichever window.
    /// The program obeys that without a recorder too.
    #[test]
    fn a_mikro_that_was_switched_off_is_not_taken_without_a_recorder() {
        let dir = std::env::temp_dir().join(format!("isobront-off-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        for on in [false, true] {
            let settings = dir.join("settings.json");
            fs::write(&settings, format!(r#"{{"mikro": {{"on": {on}}}}}"#)).unwrap();
            let mut app = offline(&dir);
            let lights = Lights::default();
            let theirs = lights.clone();
            let kept = Kept { settings, runtime_dir: Some(dir.join("runtime")) };
            app.use_mikro(
                Box::new(move || {
                    let theirs = theirs.clone();
                    MikroAt::Model(Box::new(move || Some(theirs.next())))
                }),
                Some(kept),
            );
            assert_eq!(app.desk.state().mikro.on, on);
            if on {
                until("light", || lights.shine());
            } else {
                thread::sleep(Duration::from_millis(100));
                assert_eq!(lights.went(), [], "it is left alone");
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// When the light of a Mikro went on or off, with the number of the Mikro:
    /// each one that is opened has its own. One of them can be dark for less
    /// than a millisecond before the next one is lit, so nobody can wait for
    /// that. It is read here afterwards.
    #[derive(Clone, Default)]
    struct Lights {
        opened: Arc<AtomicUsize>,
        went: Arc<Mutex<Vec<(usize, bool)>>>,
    }

    impl Lights {
        fn next(&self) -> Box<dyn isobront_link::Wire> {
            let number = self.opened.fetch_add(1, Ordering::SeqCst) + 1;
            Box::new(Slow { number, lights: self.clone() })
        }

        fn went(&self) -> Vec<(usize, bool)> {
            self.went.lock().unwrap().clone()
        }

        /// The last one that changed is lit.
        fn shine(&self) -> bool {
            self.went().last().is_some_and(|(_, on)| *on)
        }
    }

    /// A Mikro that nobody touches. Each report that is written to it takes
    /// it 40 ms.
    struct Slow {
        number: usize,
        lights: Lights,
    }

    impl isobront_link::Wire for Slow {
        fn read(&mut self, _report: &mut [u8], limit: Duration) -> std::io::Result<usize> {
            thread::sleep(limit);
            Ok(0)
        }
        fn write(&mut self, _report: &[u8]) -> std::io::Result<()> {
            thread::sleep(Duration::from_millis(40));
            Ok(())
        }
        fn light(&mut self, on: bool) -> std::io::Result<()> {
            self.lights.went.lock().unwrap().push((self.number, on));
            Ok(())
        }
    }

    fn until(what: &str, check: impl Fn() -> bool) {
        let began = Instant::now();
        while !check() {
            assert!(began.elapsed() < Duration::from_secs(5), "no {what}");
            thread::sleep(Duration::from_millis(2));
        }
    }

    /// The offline window has the Mikro until it has a recorder. Then the
    /// connection takes it over, and the window stands still for neither.
    /// Another window that waits for the Mikro does not get it meanwhile.
    #[test]
    fn a_connection_takes_the_mikro_over_from_the_offline_window() {
        let dir = std::env::temp_dir().join(format!("isobront-mikro-{}", std::process::id()));
        let ctx = egui::Context::default();
        let mut app = offline(&dir);
        // The offline window never writes over this. The one with a recorder
        // does, when there is something to keep.
        let settings = dir.join("settings.json");
        fs::create_dir(&dir).unwrap();
        fs::write(&settings, "{ not json").unwrap();
        let (lights, runtime) = (Lights::default(), dir.join("runtime"));
        let (theirs, place) = (lights.clone(), runtime.clone());
        app.use_mikro(
            Box::new(move || {
                let theirs = theirs.clone();
                MikroAt::OneUser(place.clone(), Box::new(move || Some(theirs.next())))
            }),
            Some(Kept { settings: settings.clone(), runtime_dir: Some(runtime.clone()) }),
        );
        let has_it = |app: &App| app.desk.state().mikro.open && lights.shine();
        until("Mikro without a recorder", || has_it(&app));

        // A connection that could not be made changes nothing.
        let connect = |app: &mut App, opened| {
            let (done, next) = mpsc::channel();
            done.send(opened).unwrap();
            app.next = Some(next);
            let began = Instant::now();
            app.update_connection(&ctx);
            began.elapsed()
        };
        connect(&mut app, Err(LinkError::InUse));
        assert!(matches!(app.desk, Connection::Offline(_)) && has_it(&app));

        // Its pads are drums just now, and so they are with a recorder.
        let Connection::Offline(desk) = &app.desk else { unreachable!() };
        desk.engine().mikro_chosen(true, MikroMode::Pads);

        // Another program asks for it all the time.
        let other = {
            let lock = fs::File::open(runtime.join("mikro.lock")).unwrap();
            let ends = Arc::<AtomicBool>::default();
            let ended = ends.clone();
            let asks = thread::spawn(move || {
                let mut had = 0;
                while !ended.load(Ordering::SeqCst) {
                    if lock.try_lock().is_ok() {
                        had += 1;
                        lock.unlock().unwrap();
                    }
                    thread::sleep(Duration::from_micros(200));
                }
                had
            });
            move || {
                ends.store(true, Ordering::SeqCst);
                asks.join().unwrap()
            }
        };
        let options = Options {
            target: Target::Pipes { rx: dir.join("no-recorder"), tx: dir.join("no-recorder") },
            runtime_dir: Some(runtime),
            settings: Some(settings.clone()),
            on_change: None,
        };
        // Five reports make it dark.
        let took = connect(&mut app, Ok(Connection::Owner(Link::start(options).unwrap())));
        assert!(took < Duration::from_millis(150), "{took:?}");
        assert!(matches!(app.desk, Connection::Owner(_)) && !app.desk.state().mikro.open);
        until("Mikro with a recorder", || {
            assert_eq!(app.desk.state().mikro_trouble(), None);
            has_it(&app)
        });
        // The window's was dark before the one of the connection was lit.
        assert_eq!(lights.went(), [(1, true), (1, false), (2, true)]);
        assert_eq!(other(), 0, "times that the other one could have had it");
        assert_eq!(app.desk.state().mikro.mode, MikroMode::Pads);
        let kept = || fs::read_to_string(&settings).unwrap().contains(r#""mode": "pads""#);
        until("choice in the file", kept);
        drop(app);
        assert_eq!(lights.went()[3..], [(2, false)], "the window that ends leaves it dark");
        fs::remove_dir_all(dir).unwrap();
    }
}
