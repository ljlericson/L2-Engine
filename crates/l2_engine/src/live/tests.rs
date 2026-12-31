use super::*;
use crate::test_util::TestDirectory;

fn status(code: &str, state: State) -> Status {
    Status {
        code: code.into(),
        state,
    }
}

#[test]
fn a_status_survives_being_written() {
    let problem = "src/lib.rs:3: no\n\nsrc/a.rs:1: also no".to_owned();
    let states = [
        State::Ready,
        State::Building,
        State::Failed(problem),
        State::Restart,
    ];
    for state in states {
        let status = status("/some where/a.so", state);
        assert_eq!(Status::from_text(&status.to_text()), Some(status));
    }
    assert_eq!(Status::from_text(""), None);
    assert_eq!(Status::from_text("a.so\nready"), None);
}

#[test]
fn changes_are_noticed_once_and_none_is_missed() {
    let directory = TestDirectory::new("live");
    let file = directory.path().join("status");
    let write = |status: Status| fs::write(&file, status.to_text()).unwrap();
    let mut live = Live::new(file.clone(), "1".into());
    let mut now = Instant::now();
    let mut look = |live: &mut Live| {
        now += Duration::from_millis(100);
        live.look(now)
    };
    assert!(look(&mut live).is_none());

    write(status("1", State::Building));
    assert!(matches!(
        look(&mut live),
        Some(Change::State(State::Building))
    ));
    assert!(live.is_building());
    assert!(look(&mut live).is_none());

    // The next build has already begun when the game sees the code.
    write(status("2", State::Building));
    assert!(look(&mut live).is_none());
    assert!(matches!(look(&mut live), Some(Change::Code(path)) if path == Path::new("2")));
    assert!(look(&mut live).is_none());

    // The game is asked until it agrees.
    write(status("2", State::Restart));
    assert!(matches!(
        look(&mut live),
        Some(Change::State(State::Restart))
    ));
    let questions = (0..20).filter(|_| matches!(look(&mut live), Some(Change::Restart)));
    assert_eq!(questions.count(), 4);
    assert!(!kept(&file).exists());
    live.leave();
    assert!(kept(&file).exists());
}

struct Counter(u32);

impl Game for Counter {
    fn new(_: &mut Engine) -> Result<Self, BoxError> {
        Ok(Self(0))
    }

    fn render(&self, _: &Engine, _: &mut Scene) {
        panic!("{}", self.0);
    }
}

#[test]
fn a_game_keeps_its_memory_when_the_code_changes() {
    let game: Box<dyn AnyGame> = Box::new(Counter(7));
    let code = Code::of::<Counter>();
    assert_eq!(game.game_type(), code.game);
    let place = &raw const *game;
    // SAFETY: It is a `Counter`.
    let game = unsafe { (code.adopt)(game) };
    assert!(std::ptr::addr_eq(place, &raw const *game));
    // SAFETY: As above.
    let counter = unsafe { Box::from_raw(Box::into_raw(game).cast::<Counter>()) };
    assert_eq!(counter.0, 7);
}
