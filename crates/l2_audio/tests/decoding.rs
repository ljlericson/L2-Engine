//! Reads the same tone from files of every supported format: 440 Hz for a quarter
//! of a second.

use l2_audio::{Music, Sound};

fn read(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/files/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(path).unwrap()
}

#[test]
fn every_format_can_be_decoded() {
    for name in ["tone.wav", "tone.ogg", "tone.flac", "tone.mp3"] {
        let sound = Sound::decode(read(name)).unwrap();
        let seconds = sound.duration().as_secs_f32();
        // MP3 files are filled up with silence.
        let extra = if name == "tone.mp3" { 0.06 } else { 0.001 };
        assert!(
            (0.249..0.25 + extra).contains(&seconds),
            "{name}: {seconds}"
        );
        assert!(Music::decode(read(name)).is_ok());
    }
}

#[test]
fn other_files_are_refused() {
    let mut cut_off = read("tone.ogg");
    cut_off.truncate(20);
    for file in [Vec::new(), b"This is no sound.".repeat(100), cut_off] {
        assert!(Sound::decode(file.clone()).is_err());
        let error = Music::decode(file).unwrap_err().to_string();
        assert!(error.starts_with("could not decode the sound: "), "{error}");
    }
}
