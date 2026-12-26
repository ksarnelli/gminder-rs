//! Alert sounds and speech.

use std::path::{Component, Path, Prefix};
use windows::Win32::Media::Audio::{
    PlaySoundW, SND_ALIAS, SND_ASYNC, SND_FILENAME, SND_FLAGS, SND_NODEFAULT, SND_SYSTEM,
};
use windows::Win32::Media::Speech::{ISpVoice, SPF_IS_NOT_XML, SpVoice};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::core::HSTRING;

/// Accepts .wav files on a local drive letter. A network path would make Windows send the
/// user's credentials to whatever machine it names.
pub fn is_playable(path: &str) -> bool {
    let path = Path::new(path);
    let local = matches!(
        path.components().next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_))
    );
    local
        && path.is_absolute()
        && path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("wav"))
}

/// Plays a file, or the Windows notification sound if there is none.
pub fn play(path: &str) {
    let common = SND_ASYNC | SND_SYSTEM | SND_NODEFAULT;
    let play = |name: &HSTRING, kind: SND_FLAGS| {
        // SAFETY: `name` is a valid string for the call; Windows copies it for async playback.
        unsafe { PlaySoundW(name, None, common | kind) }.as_bool()
    };
    if !is_playable(path) || !play(&HSTRING::from(path), SND_FILENAME) {
        play(&HSTRING::from("Notification.Default"), SND_ALIAS);
    }
}

/// The .wav files that come with Windows.
pub fn windows_sounds() -> Vec<String> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let mut sounds: Vec<String> = std::fs::read_dir(Path::new(&root).join("Media"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.path().to_str().map(String::from))
        .filter(|path| is_playable(path))
        .collect();
    sounds.sort();
    sounds
}

/// Reads the sentences out loud, one after another, without blocking the caller.
pub fn speak(sentences: Vec<String>) {
    std::thread::spawn(move || {
        // SAFETY: COM is set up for this thread before use, and the voice is dropped before
        // COM is torn down.
        unsafe {
            if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                return;
            }
            if let Ok(voice) = CoCreateInstance::<_, ISpVoice>(&SpVoice, None, CLSCTX_ALL) {
                for sentence in sentences {
                    // Titles come from other people's invitations: never read them as markup.
                    let _ = voice.Speak(&HSTRING::from(sentence), SPF_IS_NOT_XML.0 as u32, None);
                }
            }
            CoUninitialize();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::is_playable;

    #[test]
    fn only_local_wav_files() {
        assert!(is_playable(r"C:\Windows\Media\chimes.wav"));
        assert!(is_playable(r"D:\sounds\Ding.WAV"));
        for bad in [
            "",
            "chimes.wav",
            r"C:chimes.wav",
            r"C:\Windows\notepad.exe",
            r"\\server\share\a.wav",
            r"//server/share/a.wav",
            r"\\?\UNC\server\share\a.wav",
            r"\\.\pipe\a.wav",
        ] {
            assert!(!is_playable(bad), "{bad}");
        }
    }
}
