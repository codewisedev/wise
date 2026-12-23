//! The pet process: a small see-through window with the robot and, when it has something to say,
//! a speech bubble above it.
#[cfg(target_os = "linux")]
use super::x11;
use super::{Colors, Mood, Reply, State, sprite};
use iced::{
    Background, Border, Color, Element, Event, Point, Rectangle, Size, Subscription, Task, Theme,
    Vector, alignment,
    futures::SinkExt,
    mouse, padding,
    widget::{Space, button, container, image, pin, row, stack, text},
    window,
};
use std::{
    io::{BufRead, Write},
    path::PathBuf,
    sync::OnceLock,
    time::Duration,
};

/// Screen pixels per art pixel.
const SCALE: f32 = 3.0;
const PET: f32 = sprite::SIZE as f32 * SCALE;
/// The room a bubble gets.
const BUBBLE: Size = Size::new(272.0, 88.0);
/// The window on X11: room for a bubble on every side of the robot in its middle. It keeps this
/// size, and is cut down to the robot and the bubble there is. Growing it with the bubble does not
/// work there: the new area is black until the next frame, and moving a window under a resting
/// pointer tells it that the pointer left, which closes the bubble again.
const ROOM: Size = Size::new(2.0 * BUBBLE.width - PET, 2.0 * BUBBLE.height + PET);
/// The window elsewhere. It takes the pointer as a whole, so it covers nothing but the robot and
/// grows while something is said.
const TIGHT: Size = Size::new(PET, PET);
/// Distance from the screen's corner on the first day.
const MARGIN: Point = Point::new(28.0, 60.0);
/// Movement that makes a press a drag instead of a click.
const DRAG: f32 = 4.0;
/// Animation frames: how long a notice, a change of mood and an approval request are shown.
const NOTE: u64 = 9 * sprite::FPS;
const SAY: u64 = 5 * sprite::FPS;
const ASK: u64 = 14 * sprite::FPS;
/// Time without anything to do before it dozes off.
const DOZE: u64 = 180 * sprite::FPS;

/// Where the pet stood last time. Read before the window exists, because the window's position
/// has to be known when it is created.
static LEFT_AT: OnceLock<Option<Point>> = OnceLock::new();

#[cfg(not(target_os = "linux"))]
mod x11 {
    pub fn pointer() -> Option<iced::Point> {
        None
    }
    pub fn clear(_: u32) {}
    pub fn cut(_: u32, _: &[iced::Rectangle]) {}
}

#[derive(Debug, Clone)]
enum Message {
    Frame,
    State(State),
    /// Wise has gone.
    Gone,
    Opened(window::Id),
    /// The window with the number the system knows it by.
    Ready(window::Id, u64),
    Monitor(Option<Size>),
    At(Option<Point>),
    Scale(f32),
    Event(Event),
    Menu(Reply),
}

struct Press {
    /// Where on the robot it was grabbed.
    grip: Vector,
    from: Point,
    dragging: bool,
}

struct Pet {
    file: PathBuf,
    window: Option<window::Id>,
    /// The window on the X server; `None` elsewhere.
    x11: Option<u32>,
    /// The window's size while nothing is said: `ROOM` or `TIGHT`.
    rest: Size,
    monitor: Option<Size>,
    scale: f32,
    state: State,
    /// Frames since the start.
    t: u64,
    /// The notice being told, and until when.
    note: Option<(super::Note, u64)>,
    told: Option<String>,
    say_until: u64,
    quiet_since: u64,
    hovered: bool,
    menu: bool,
    press: Option<Press>,
    /// The pointer on the screen, as the last pointer event gave it.
    cursor: Point,
    /// Top left of the robot on the screen; the bubble grows away from it.
    at: Point,
    /// Top left of the window, as the system last reported it.
    origin: Point,
    placed: (Point, Size),
    /// What the X11 window was last cut down to.
    parts: Vec<Rectangle>,
    shown: bool,
}

pub fn run(file: PathBuf) -> iced::Result {
    let left_at = std::fs::read(&file)
        .ok()
        .and_then(|b| serde_json::from_slice::<[f32; 2]>(&b).ok())
        .map(|[x, y]| Point::new(x, y));
    let rest = if cfg!(target_os = "linux") && !crate::ui::components::native_wayland() {
        ROOM
    } else {
        TIGHT
    };
    let position = match left_at {
        Some(point) => window::Position::Specific(point - middle(rest)),
        None => window::Position::SpecificWith(corner),
    };
    let _ = LEFT_AT.set(left_at);
    iced::application(
        move || Pet::boot(file.clone(), rest),
        Pet::update,
        Pet::view,
    )
    .title("Wise pet")
    .theme(|_: &Pet| Theme::Dark)
    .style(|_, _| iced::theme::Style {
        background_color: Color::TRANSPARENT,
        text_color: Color::WHITE,
    })
    .subscription(Pet::subscription)
    .window(window::Settings {
        size: rest,
        position,
        // On X11 it is shown once it is see-through.
        visible: rest != ROOM,
        decorations: false,
        transparent: true,
        resizable: false,
        level: window::Level::AlwaysOnTop,
        #[cfg(target_os = "linux")]
        platform_specific: window::settings::PlatformSpecific {
            application_id: "wise-pet".into(),
            // Not a window the desktop manages: no dock entry, no Alt+Tab, always in front.
            override_redirect: true,
        },
        #[cfg(target_os = "windows")]
        platform_specific: window::settings::PlatformSpecific {
            skip_taskbar: true,
            ..Default::default()
        },
        ..Default::default()
    })
    .run()
}

/// From the corner of a window at rest to the robot in its middle.
fn middle(rest: Size) -> Vector {
    Vector::new((rest.width - PET) / 2.0, (rest.height - PET) / 2.0)
}

/// Where the window goes to put the robot near the corner of the screen.
fn corner(rest: Size, monitor: Size) -> Point {
    let robot = Point::new(
        (monitor.width - PET - MARGIN.x).max(0.0),
        (monitor.height - PET - MARGIN.y).max(0.0),
    );
    robot - middle(rest)
}

/// Lines from Wise, read on their own thread because standard input cannot be waited on otherwise.
fn commands() -> impl iced::futures::Stream<Item = Message> {
    iced::stream::channel(16, async |mut out| {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                if let Some(state) = State::from_line(&line)
                    && tx.send(state).is_err()
                {
                    return;
                }
            }
        });
        while let Some(state) = rx.recv().await {
            let _ = out.send(Message::State(state)).await;
        }
        let _ = out.send(Message::Gone).await;
    })
}

fn answer(reply: Reply) {
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{}", reply.word()).and_then(|()| out.flush());
}

impl Pet {
    fn boot(file: PathBuf, rest: Size) -> (Self, Task<Message>) {
        (Self::new(file, rest), Task::none())
    }
    fn new(file: PathBuf, rest: Size) -> Self {
        let at = LEFT_AT.get().copied().flatten().unwrap_or_default();
        Self {
            file,
            window: None,
            x11: None,
            rest,
            monitor: None,
            scale: 1.0,
            state: State::default(),
            t: 0,
            note: None,
            told: None,
            say_until: 0,
            quiet_since: 0,
            hovered: false,
            menu: false,
            press: None,
            cursor: Point::ORIGIN,
            at,
            origin: Point::ORIGIN,
            placed: (at - middle(rest), rest),
            parts: vec![],
            shown: rest != ROOM,
        }
    }
    fn mood(&self) -> Mood {
        if self.press.as_ref().is_some_and(|p| p.dragging) {
            return Mood::Held;
        }
        if let Some((note, _)) = &self.note {
            return note.mood;
        }
        let dozing = self.t.saturating_sub(self.quiet_since) > DOZE && !self.hovered;
        match self.state.mood {
            Mood::Idle if dozing => Mood::Sleeping,
            mood => mood,
        }
    }
    /// What the bubble says now.
    fn words(&self) -> Option<&str> {
        if self.press.as_ref().is_some_and(|p| p.dragging) {
            return None;
        }
        if let Some((note, _)) = &self.note {
            return Some(&note.text);
        }
        (!self.state.say.is_empty() && (self.hovered || self.t < self.say_until))
            .then_some(self.state.say.as_str())
    }
    fn visible(&self) -> bool {
        self.state.stay
            || self.state.mood != Mood::Idle
            || self.note.is_some()
            || self.menu
            || self.press.is_some()
    }
    /// The window that holds the robot at `at`, and the bubble if there is one.
    fn frame(&self) -> (Point, Size) {
        let size = if self.grown() {
            Size::new(BUBBLE.width, PET + BUBBLE.height)
        } else {
            self.rest
        };
        (self.at - self.robot(), size)
    }
    fn talking(&self) -> bool {
        self.words().is_some() || self.menu
    }
    fn grown(&self) -> bool {
        self.rest == TIGHT && self.talking()
    }
    /// Where in the window the robot stands.
    fn robot(&self) -> Vector {
        if self.grown() {
            let bubble = self.bubble_place();
            Vector::new((-bubble.x).max(0.0), (-bubble.y).max(0.0))
        } else {
            middle(self.rest)
        }
    }
    /// From the robot to the bubble: towards the middle of the screen, above the robot unless it
    /// stands at the very top.
    fn bubble_place(&self) -> Vector {
        Vector::new(
            if self.leans_left() {
                PET - BUBBLE.width
            } else {
                0.0
            },
            if self.under() { PET } else { -BUBBLE.height },
        )
    }
    /// What there is of the window, in its physical pixels: the robot, and the bubble's room.
    fn parts(&self) -> Vec<Rectangle> {
        let robot = Point::ORIGIN + self.robot();
        let bubble = Rectangle::new(robot + self.bubble_place(), BUBBLE);
        std::iter::once(Rectangle::new(robot, TIGHT))
            .chain(self.talking().then_some(bubble))
            .map(|part| part * self.scale)
            .collect()
    }
    fn leans_left(&self) -> bool {
        // Screens side by side share one coordinate space.
        self.monitor
            .is_some_and(|m| (self.at.x + PET / 2.0).rem_euclid(m.width.max(1.0)) > m.width / 2.0)
    }
    fn under(&self) -> bool {
        self.at.y < BUBBLE.height
    }
    /// Moves, resizes, cuts, shows or hides the window when what it should hold has changed.
    fn arrange(&mut self) -> Task<Message> {
        let Some(id) = self.window else {
            return Task::none();
        };
        let mut tasks = vec![];
        let frame = self.frame();
        if frame != self.placed {
            if frame.1 != self.placed.1 {
                tasks.push(window::resize(id, frame.1));
            }
            tasks.push(window::move_to(id, frame.0));
            self.placed = frame;
        }
        if let Some(window) = self.x11 {
            let parts = self.parts();
            if parts != self.parts {
                x11::cut(window, &parts);
                self.parts = parts;
            }
        }
        let visible = self.visible();
        if visible != self.shown {
            self.shown = visible;
            let mode = if visible {
                window::Mode::Windowed
            } else {
                window::Mode::Hidden
            };
            tasks.push(window::set_mode(id, mode));
        }
        Task::batch(tasks)
    }
    fn subscription(&self) -> Subscription<Message> {
        // Hidden, it waits for the next line without waking up.
        let frames = if self.visible() {
            iced::time::every(Duration::from_millis(1000 / sprite::FPS)).map(|_| Message::Frame)
        } else {
            Subscription::none()
        };
        Subscription::batch([
            frames,
            Subscription::run(commands),
            window::open_events().map(Message::Opened),
            iced::event::listen_with(|event, _, _| match event {
                Event::Mouse(_) | Event::Window(window::Event::Moved(_)) => {
                    Some(Message::Event(event))
                }
                _ => None,
            }),
        ])
    }
    fn update(&mut self, message: Message) -> Task<Message> {
        let extra = self.handle(message);
        Task::batch([extra, self.arrange()])
    }
    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Gone => return iced::exit(),
            Message::Opened(id) => {
                return window::raw_id::<Message>(id).map(move |number| Message::Ready(id, number));
            }
            Message::Ready(id, number) => {
                self.window = Some(id);
                if self.rest == ROOM {
                    let window = number as u32; // X11 numbers have 32 bits
                    x11::clear(window);
                    self.x11 = Some(window);
                }
                return Task::batch([
                    window::monitor_size(id).map(Message::Monitor),
                    window::position(id).map(Message::At),
                    window::scale_factor(id).map(Message::Scale),
                ]);
            }
            Message::Monitor(size) => self.monitor = size,
            Message::Scale(scale) => self.scale = scale.max(0.1),
            Message::At(at) => {
                if let Some(at) = at {
                    self.at = at + middle(self.rest);
                    self.origin = at;
                    self.placed.0 = at;
                }
            }
            Message::Frame => {
                self.t += 1;
                if self
                    .note
                    .as_ref()
                    .is_some_and(|(_, until)| self.t >= *until)
                {
                    self.note = None;
                    self.quiet_since = self.t;
                }
            }
            Message::State(state) => self.told(state),
            Message::Menu(reply) => {
                self.menu = false;
                answer(reply);
            }
            Message::Event(event) => return self.event(event),
        }
        Task::none()
    }
    fn told(&mut self, state: State) {
        if (state.mood, &state.say) != (self.state.mood, &self.state.say) {
            self.quiet_since = self.t;
            self.say_until = match state.mood {
                Mood::Waiting => self.t + ASK,
                Mood::Working => self.t + SAY,
                _ => 0,
            };
        }
        if let Some(note) = &state.note
            && self.told.as_ref() != Some(&note.id)
        {
            self.told = Some(note.id.clone());
            self.note = Some((note.clone(), self.t + NOTE));
        }
        self.state = state;
    }
    fn event(&mut self, event: Event) -> Task<Message> {
        match event {
            Event::Window(window::Event::Moved(origin)) => self.origin = origin,
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                self.cursor = self.origin + Vector::new(position.x, position.y);
                self.hovered = true;
                let on_screen = self.pointer();
                if let Some(press) = &mut self.press {
                    if !press.dragging && press.from.distance(on_screen) > DRAG {
                        press.dragging = true;
                        self.menu = false;
                        if crate::ui::components::native_wayland()
                            && let Some(id) = self.window
                        {
                            // Only the compositor may move a Wayland window.
                            self.press = None;
                            return window::drag(id);
                        }
                    }
                    if press.dragging {
                        self.at = on_screen - press.grip;
                    }
                }
            }
            Event::Mouse(mouse::Event::CursorLeft) => self.hovered = false,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let from = self.pointer();
                if self.on_robot() {
                    self.press = Some(Press {
                        grip: from - self.at,
                        from,
                        dragging: false,
                    });
                } else if !self.menu {
                    self.clicked();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if let Some(press) = self.press.take() {
                    if press.dragging {
                        self.quiet_since = self.t;
                        let place = serde_json::json!([self.at.x.round(), self.at.y.round()]);
                        if let Err(e) = std::fs::write(&self.file, place.to_string()) {
                            eprintln!("Wise pet could not remember its place: {e}");
                        }
                    } else if self.menu {
                        self.menu = false;
                    } else {
                        self.clicked();
                    }
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => {
                self.menu = !self.menu;
            }
            _ => {}
        }
        Task::none()
    }
    /// The pointer on the screen, in the window's units.
    fn pointer(&self) -> Point {
        match self.x11.and_then(|_| x11::pointer()) {
            Some(at) => Point::new(at.x / self.scale, at.y / self.scale),
            // Elsewhere moves of the window and the pointer are reported in order, so the last
            // reported origin is the one the last pointer position was measured from.
            _ => self.cursor,
        }
    }
    /// Whether the pointer is on the robot rather than on the bubble. Asked of the screen, not of
    /// the window: the bubble that opens under a resting pointer moves the window's corner.
    fn on_robot(&self) -> bool {
        let on = self.pointer() - self.at;
        (0.0..PET).contains(&on.x) && (0.0..PET).contains(&on.y)
    }
    fn clicked(&mut self) {
        answer(match (&self.note, self.state.mood) {
            (Some(_), _) => Reply::Inbox,
            (None, Mood::Working | Mood::Waiting) => Reply::Runs,
            _ => Reply::Open,
        });
        self.note = None;
        self.say_until = 0;
    }
    fn view(&self) -> Element<'_, Message> {
        let pixels = sprite::draw(self.mood(), self.t, &self.state.colors);
        let side = sprite::SIZE as u32;
        let robot = image(image::Handle::from_rgba(side, side, pixels))
            .width(PET)
            .height(PET)
            .filter_method(image::FilterMethod::Nearest);
        let place = Point::ORIGIN + self.robot();
        let robot = pin(robot).position(place);
        if !self.talking() {
            return robot.into();
        }
        let side = if self.leans_left() {
            alignment::Horizontal::Right
        } else {
            alignment::Horizontal::Left
        };
        let (edge, gap) = if self.under() {
            (alignment::Vertical::Top, padding::top(4))
        } else {
            (alignment::Vertical::Bottom, padding::bottom(4))
        };
        let bubble = container(self.bubble())
            .width(BUBBLE.width)
            .height(BUBBLE.height)
            .align_x(side)
            .align_y(edge)
            .padding(gap);
        stack![robot, pin(bubble).position(place + self.bubble_place())].into()
    }
    fn bubble(&self) -> Element<'_, Message> {
        let colors = self.state.colors.clone();
        let content: Element<'_, Message> = if self.menu {
            row![
                self.choice("Open Wise", Reply::Open),
                self.choice("Hide pet", Reply::Hide)
            ]
            .spacing(6)
            .into()
        } else if let Some(words) = self.words() {
            text(words.to_owned())
                .size(13)
                .color(rgb(colors.text))
                .into()
        } else {
            return Space::new().into();
        };
        let line = match (&self.note, self.state.mood) {
            _ if self.menu => colors.main,
            (Some((note, _)), _) if note.mood == Mood::Happy => colors.main,
            (Some(_), _) | (None, Mood::Waiting) => colors.second,
            _ => colors.main,
        };
        container(content)
            .padding([8, 12])
            .style(move |_| container::Style {
                background: Some(rgb(colors.ink).into()),
                border: Border {
                    color: rgb(line),
                    width: 2.0,
                    radius: 8.0.into(),
                },
                ..Default::default()
            })
            .into()
    }
    fn choice(&self, label: &'static str, reply: Reply) -> Element<'_, Message> {
        let Colors {
            main,
            ink,
            text: words,
            ..
        } = self.state.colors.clone();
        button(text(label).size(13))
            .padding([5, 10])
            .on_press(Message::Menu(reply))
            .style(move |_, status| {
                let lit = matches!(status, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: lit.then(|| Background::from(rgb(main))),
                    text_color: rgb(if lit { ink } else { words }),
                    border: Border {
                        radius: 5.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }
            })
            .into()
    }
}

fn rgb([r, g, b]: [u8; 3]) -> Color {
    Color::from_rgb8(r, g, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pet::Note;

    fn pet() -> Pet {
        let mut pet = Pet::new("/nonexistent/pet.json".into(), TIGHT);
        pet.monitor = Some(Size::new(1920.0, 1080.0));
        pet.at = Point::new(1700.0, 900.0);
        pet
    }
    fn frames(pet: &mut Pet, count: u64) {
        for _ in 0..count {
            let _ = pet.update(Message::Frame);
        }
    }
    fn state(mood: Mood, say: &str) -> State {
        State {
            mood,
            say: say.into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_notice_is_told_once_and_then_the_work_goes_on() {
        let mut pet = pet();
        let mut busy = state(Mood::Working, "Working on Fix login");
        busy.note = Some(Note {
            id: "a".into(),
            mood: Mood::Happy,
            text: "Done".into(),
        });
        let _ = pet.update(Message::State(busy.clone()));
        assert_eq!((pet.mood(), pet.words()), (Mood::Happy, Some("Done")));
        frames(&mut pet, NOTE);
        assert_eq!((pet.mood(), pet.words()), (Mood::Working, None));
        busy.say = "Working on 2 tasks".into();
        let _ = pet.update(Message::State(busy));
        assert_eq!(
            pet.mood(),
            Mood::Working,
            "the same notice is not told again"
        );
    }

    #[test]
    fn it_dozes_off_when_nothing_happens_and_wakes_for_work() {
        let mut pet = pet();
        frames(&mut pet, DOZE + 1);
        assert_eq!(pet.mood(), Mood::Sleeping);
        let _ = pet.update(Message::State(state(Mood::Working, "")));
        assert_eq!(pet.mood(), Mood::Working);
    }

    #[test]
    fn told_not_to_stay_it_shows_only_while_there_is_something_to_tell() {
        let mut pet = pet();
        let away = |mood| State {
            stay: false,
            ..state(mood, "")
        };
        let _ = pet.update(Message::State(away(Mood::Idle)));
        assert!(!pet.visible());
        let _ = pet.update(Message::State(away(Mood::Waiting)));
        assert!(pet.visible());
    }

    #[test]
    fn the_bubble_grows_towards_the_middle_and_the_robot_does_not_move() {
        let mut pet = pet();
        assert_eq!(pet.frame(), (pet.at, Size::new(PET, PET)));
        let _ = pet.update(Message::State(state(Mood::Waiting, "Approve the plan?")));
        let (corner, size) = pet.frame();
        assert_eq!(corner.x + size.width, pet.at.x + PET, "right edges meet");
        assert_eq!(corner.y + size.height, pet.at.y + PET, "feet stay put");
        pet.at = Point::new(10.0, 10.0);
        assert_eq!(
            pet.frame().0,
            pet.at,
            "at the top left it opens down and right"
        );
    }

    #[test]
    fn on_x11_the_window_stands_still_and_is_cut_to_the_robot_and_its_bubble() {
        let all = Rectangle::with_size(ROOM);
        for (x, y) in [(10.0, 10.0), (10.0, 900.0), (1700.0, 10.0), (1700.0, 900.0)] {
            let mut pet = Pet::new("/nonexistent/pet.json".into(), ROOM);
            pet.monitor = Some(Size::new(1920.0, 1080.0));
            pet.at = Point::new(x, y);
            let still = pet.frame();
            let robot = pet.parts();
            assert_eq!(still.0 + (robot[0].position() - Point::ORIGIN), pet.at);
            assert_eq!(
                robot.len(),
                1,
                "a click beside the robot is not for the pet"
            );
            pet.state.say = "All quiet.".into();
            pet.hovered = true;
            assert_eq!(pet.frame(), still, "nothing moves under the pointer");
            let parts = pet.parts();
            assert_eq!(parts[0], robot[0]);
            assert!(parts[1].is_within(&all), "the bubble fits at {x}, {y}");
            assert_eq!(parts[0].intersection(&parts[1]), None);
        }
    }

    #[test]
    fn the_first_place_does_not_depend_on_the_windows_size() {
        let screen = Size::new(1920.0, 1080.0);
        assert_eq!(corner(TIGHT, screen), Point::new(1772.0, 900.0));
        assert_eq!(
            corner(ROOM, screen) + middle(ROOM),
            corner(TIGHT, screen) + middle(TIGHT)
        );
    }

    #[test]
    fn a_press_that_moves_carries_the_robot_and_one_that_does_not_is_a_click() {
        let mut pet = pet();
        pet.origin = pet.at;
        pet.placed.0 = pet.at;
        let mouse = |e| Message::Event(Event::Mouse(e));
        let to = |x, y| {
            mouse(mouse::Event::CursorMoved {
                position: Point::new(x, y),
            })
        };
        let _ = pet.update(to(60.0, 60.0));
        let _ = pet.update(mouse(mouse::Event::ButtonPressed(mouse::Button::Left)));
        let _ = pet.update(to(62.0, 60.0));
        assert_ne!(pet.mood(), Mood::Held);
        let _ = pet.update(to(90.0, 40.0));
        assert_eq!(pet.mood(), Mood::Held);
        assert_eq!(pet.at, Point::new(1730.0, 880.0));
        let _ = pet.update(mouse(mouse::Event::ButtonReleased(mouse::Button::Left)));
        assert_eq!(pet.at, Point::new(1730.0, 880.0));
        assert!(pet.press.is_none());
    }

    #[test]
    fn it_can_be_grabbed_after_hovering_opened_the_bubble() {
        let mut pet = pet();
        pet.origin = pet.at;
        pet.placed.0 = pet.at;
        pet.state.say = "5 unread in your inbox.".into();
        pet.say_until = 0;
        let mouse = |e| Message::Event(Event::Mouse(e));
        let _ = pet.update(mouse(mouse::Event::CursorMoved {
            position: Point::new(60.0, 60.0),
        }));
        let (corner, size) = pet.frame();
        assert!(size.width > PET, "the bubble is open");
        let _ = pet.update(Message::Event(Event::Window(window::Event::Moved(corner))));
        let _ = pet.update(mouse(mouse::Event::ButtonPressed(mouse::Button::Left)));
        assert!(pet.press.is_some(), "the robot is held, not its bubble");
    }
}
