//! Alert sounds and speech.

use serde::Serialize;
use std::path::{Component, Path, Prefix};
use std::thread::JoinHandle;
use windows::Win32::Media::Audio::{
    PlaySoundW, SND_ALIAS, SND_ASYNC, SND_FILENAME, SND_FLAGS, SND_NODEFAULT, SND_SYSTEM,
};
use windows::Win32::Media::Speech::{
    ISpObjectToken, ISpObjectTokenCategory, ISpStream, ISpVoice, SPF_IS_NOT_XML,
    SpObjectTokenCategory, SpVoice,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, Result, w};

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

/// Where Windows registers voices. The newer list has some that the older one lacks.
const VOICE_LISTS: [PCWSTR; 2] = [
    w!(r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Speech_OneCore\Voices"),
    w!(r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Speech\Voices"),
];

#[derive(Serialize, Debug)]
pub struct Voice {
    /// Its full registry path.
    pub id: String,
    pub name: String,
}

/// Runs `work` on a new thread that has COM set up.
fn with_com<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> JoinHandle<Result<T>> {
    std::thread::spawn(move || {
        // SAFETY: paired with the call below, on the same thread. `work` has dropped its COM
        // objects by the time it returns, and `T` can't hold any, since they aren't `Send`.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        let result = work();
        unsafe { CoUninitialize() };
        result
    })
}

/// Copies a string that COM allocated and frees it.
///
/// # Safety
/// `text` must be a valid string from the COM allocator, and not used again.
unsafe fn take(text: PWSTR) -> String {
    unsafe {
        let copy = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0.cast()));
        copy
    }
}

/// Every installed voice, once each. Needs COM.
fn find_voices() -> Vec<(Voice, ISpObjectToken)> {
    let mut found: Vec<(Voice, ISpObjectToken)> = Vec::new();
    for list in VOICE_LISTS {
        // SAFETY: ordinary COM calls; the strings returned are ours to free.
        let read = || unsafe {
            let category: ISpObjectTokenCategory =
                CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_ALL)?;
            category.SetId(list, false)?;
            let tokens = category.EnumTokens(None, None)?;
            let mut count = 0;
            tokens.GetCount(&mut count)?;
            for index in 0..count {
                let token = tokens.Item(index)?;
                let voice = Voice {
                    id: take(token.GetId()?),
                    // The same voice is "... Desktop" in the older list.
                    name: take(token.GetStringValue(None)?).replace(" Desktop", ""),
                };
                if !found.iter().any(|(v, _)| v.name == voice.name) {
                    found.push((voice, token));
                }
            }
            Result::Ok(())
        };
        // A PC may lack one of the lists.
        let _ = { read }();
    }
    found.sort_by(|(a, _), (b, _)| a.name.cmp(&b.name));
    found
}

pub fn voices() -> Vec<Voice> {
    with_com(|| Ok(find_voices().into_iter().map(|(voice, _)| voice).collect()))
        .join()
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
}

/// Says the sentences to `output`, or out loud without one. Needs COM.
fn say(sentences: &[String], voice: &str, output: Option<&ISpStream>) -> Result<()> {
    // SAFETY: ordinary COM calls with strings that outlive them.
    unsafe {
        let speaker: ISpVoice = CoCreateInstance(&SpVoice, None, CLSCTX_ALL)?;
        if let Some(output) = output {
            speaker.SetOutput(output, true)?;
        }
        // Only ever a voice Windows lists. One that's been uninstalled or won't load gives the
        // default, since a reminder in the wrong voice beats a silent one.
        if !voice.is_empty()
            && let Some((_, token)) = find_voices().iter().find(|(v, _)| v.id == voice)
        {
            let _ = speaker.SetVoice(token);
        }
        for sentence in sentences {
            // Titles come from other people's invitations: never read them as markup.
            let _ = speaker.Speak(&HSTRING::from(sentence), SPF_IS_NOT_XML.0 as u32, None);
        }
    }
    Ok(())
}

/// Reads the sentences out loud, one after another, without blocking the caller. An empty
/// `voice` means the Windows default.
pub fn speak(sentences: Vec<String>, voice: String) {
    with_com(move || say(&sentences, &voice, None));
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Media::Audio::{WAVE_FORMAT_PCM, WAVEFORMATEX};
    use windows::Win32::Media::Speech::{SPFM_CREATE_ALWAYS, SpStream};
    use windows::core::GUID;

    /// Speaks into a file and returns what was said, so that tests make no noise.
    fn record(name: &str, voice: &str) -> Vec<u8> {
        const WAVE_FORMAT: GUID = GUID::from_u128(0xc31adbae_527f_4ff5_a230_f62bb61ff70c);
        let path = std::env::temp_dir().join(format!("gminder-{}-{name}.wav", std::process::id()));
        let (file, voice) = (HSTRING::from(path.as_path()), voice.to_owned());
        with_com(move || unsafe {
            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: 1,
                nSamplesPerSec: 16_000,
                nAvgBytesPerSec: 32_000,
                nBlockAlign: 2,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let stream: ISpStream = CoCreateInstance(&SpStream, None, CLSCTX_ALL)?;
            stream.BindToFile(
                &file,
                SPFM_CREATE_ALWAYS,
                Some(&WAVE_FORMAT),
                Some(&format),
                0,
            )?;
            say(&["Standup starts now".into()], &voice, Some(&stream))?;
            stream.Close()
        })
        .join()
        .unwrap()
        .unwrap();
        let sound = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        sound
    }

    #[test]
    fn every_voice_speaks_and_sounds_different() {
        let voices = voices();
        let mut recordings: Vec<Vec<u8>> = Vec::new();
        for (index, voice) in voices.iter().enumerate() {
            let sound = record(&index.to_string(), &voice.id);
            println!("{}: {} bytes", voice.name, sound.len());
            assert!(sound.len() > 16_000, "{} said nothing", voice.name);
            assert!(!recordings.contains(&sound), "{} was ignored", voice.name);
            recordings.push(sound);
        }
    }

    #[test]
    fn a_missing_voice_falls_back_to_the_default() {
        if !voices().is_empty() {
            assert_eq!(record("default", ""), record("missing", "no such voice"));
        }
    }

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
