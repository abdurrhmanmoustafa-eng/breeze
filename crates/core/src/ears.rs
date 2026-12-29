//! Speech to text on this PC, so a microphone that is always on sends its
//! sound nowhere. The model is NVIDIA's Parakeet (110M, English), in the form
//! the sherpa-onnx project offers. Breeze fetches it from there once.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig};

const FROM: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet_tdt_ctc_110m-en-36000-int8.tar.bz2";
const SIZE: u64 = 104_337_827;
const SHA256: &str = "17f945007b52ccd8b7200ffc7c5652e9e8e961dfdf479cefcabd06cf5703630b";
const MODEL: (&str, u64) = ("model.int8.onnx", 131_652_171);
const TOKENS: (&str, u64) = ("tokens.txt", 9_953);

/// Not with the settings: those may travel with the user's Windows profile.
fn folder() -> PathBuf {
    if let Some(d) = std::env::var_os("BREEZE_SPEECH_DIR") {
        return d.into();
    }
    let base = match std::env::var_os("BREEZE_DATA_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("app.breeze.desktop"),
    };
    base.join("speech").join("parakeet-110m-en")
}

fn whole(dir: &Path) -> bool {
    [MODEL, TOKENS].iter().all(|(name, size)| dir.join(name).metadata().is_ok_and(|m| m.len() == *size))
}

/// Is the model on this PC?
pub fn here() -> bool {
    whole(&folder())
}

/// Fetch the model. `part` hears how much of 1 is here. A download that broke
/// off goes on where it was.
pub async fn fetch(part: impl FnMut(f64)) -> Result<(), String> {
    fetch_from(FROM, (SIZE, SHA256), &folder(), part).await
}

async fn fetch_from(url: &str, (size, sha): (u64, &'static str), dir: &Path, mut part: impl FnMut(f64)) -> Result<(), String> {
    let disk = |e: std::io::Error| format!("Breeze could not save its speech model: {e}");
    std::fs::create_dir_all(dir).map_err(disk)?;
    let file = dir.join("download.part");
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .user_agent("Breeze")
        .build()
        .map_err(|e| e.to_string())?;
    let mut broke = 0;
    loop {
        let have = file.metadata().map_or(0, |m| m.len());
        if have == size {
            break;
        }
        match go_on(&client, url, &file, if have > size { 0 } else { have }, size, &mut part).await {
            Ok(()) => {}
            Err(Trouble::Disk(e)) => return Err(disk(e)),
            Err(Trouble::Net(why)) => {
                // Getting on counts as luck.
                broke = if file.metadata().map_or(0, |m| m.len()) > have { 0 } else { broke + 1 };
                if broke >= 4 {
                    return Err(format!("Breeze could not download its speech model (99 MB): {why}"));
                }
                tokio::time::sleep(Duration::from_secs(2 * broke + 1)).await;
            }
        }
    }
    let dir = dir.to_path_buf();
    tokio::task::spawn_blocking(move || {
        if digest(&file).map_err(disk)? != sha {
            let _ = std::fs::remove_file(&file);
            return Err("The speech model arrived damaged. Breeze will fetch it again.".to_string());
        }
        unpack(&file, &dir).map_err(disk)?;
        let _ = std::fs::remove_file(&file);
        if whole(&dir) { Ok(()) } else { Err("The speech model is not what Breeze expected.".into()) }
    })
    .await
    .map_err(|e| e.to_string())?
}

enum Trouble {
    Net(String),
    Disk(std::io::Error),
}

async fn go_on(client: &reqwest::Client, url: &str, file: &Path, have: u64, size: u64, part: &mut impl FnMut(f64)) -> Result<(), Trouble> {
    let net = |e: reqwest::Error| Trouble::Net(e.without_url().to_string());
    let mut req = client.get(url);
    if have > 0 {
        req = req.header("range", format!("bytes={have}-"));
    }
    let res = req.send().await.map_err(net)?.error_for_status().map_err(net)?;
    let resumed = have > 0 && res.status() == reqwest::StatusCode::PARTIAL_CONTENT;
    let mut out = std::fs::OpenOptions::new().create(true).write(true).append(resumed).truncate(!resumed).open(file).map_err(Trouble::Disk)?;
    let mut n = if resumed { have } else { 0 };
    let mut body = res.bytes_stream();
    while let Some(b) = body.next().await {
        let b = b.map_err(net)?;
        n += b.len() as u64;
        if n > size {
            return Err(Trouble::Net("the file is not the one Breeze expected".into()));
        }
        out.write_all(&b).map_err(Trouble::Disk)?;
        part(n as f64 / size as f64);
    }
    if n < size { Err(Trouble::Net("the connection broke off".into())) } else { Ok(()) }
}

fn digest(file: &Path) -> std::io::Result<String> {
    let (mut f, mut h, mut buf) = (std::fs::File::open(file)?, Sha256::new(), vec![0; 1 << 20]);
    loop {
        match f.read(&mut buf)? {
            0 => return Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect()),
            n => h.update(&buf[..n]),
        }
    }
}

/// Only the two files that are needed, by their plain names.
fn unpack(archive: &Path, dir: &Path) -> std::io::Result<()> {
    let mut tar = tar::Archive::new(bzip2::read::BzDecoder::new(std::io::BufReader::new(std::fs::File::open(archive)?)));
    for e in tar.entries()? {
        let mut e = e?;
        let name = e.path()?.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if [MODEL.0, TOKENS.0].contains(&name.as_str()) && e.header().entry_type().is_file() {
            let new = dir.join(format!("{name}.new"));
            std::io::copy(&mut e, &mut std::fs::File::create(&new)?)?;
            std::fs::rename(&new, dir.join(&name))?;
        }
    }
    Ok(())
}

pub struct Ears(OfflineRecognizer);

impl Ears {
    /// Takes two or three seconds.
    pub fn load() -> Result<Ears, String> {
        let at = |f: &str| Some(folder().join(f).to_string_lossy().into_owned());
        let mut c = OfflineRecognizerConfig::default();
        c.model_config.nemo_ctc.model = at(MODEL.0);
        c.model_config.tokens = at(TOKENS.0);
        c.model_config.num_threads = 2;
        OfflineRecognizer::create(&c).map(Ears).ok_or("Breeze could not start its speech recognition.".into())
    }

    /// The words in some sound, 16 kHz mono. Nothing for noise and silence.
    pub fn text(&self, pcm: &[i16]) -> String {
        let sound: Vec<f32> = pcm.iter().map(|s| *s as f32 / 32768.0).collect();
        let s = self.0.create_stream();
        s.accept_waveform(16_000, &sound);
        self.0.decode(&s);
        tidy(&s.get_result().map(|r| r.text).unwrap_or_default())
    }
}

/// The model stutters where two pieces of a word meet: "wrrite", "Breeeze".
fn tidy(text: &str) -> String {
    let word = |w: &str| {
        let mut out: Vec<char> = vec![];
        for c in w.chars() {
            let n = out.len();
            let same = |i: usize| n >= i && out[n - i].eq_ignore_ascii_case(&c);
            let letter = c.is_alphabetic();
            // Never three times the same letter, and no English word starts
            // with a consonant and then a double one.
            if letter && same(1) && (same(2) || n == 2 && !"aeiou".contains(c.to_ascii_lowercase()) && !"aeiou".contains(out[0].to_ascii_lowercase())) {
                continue;
            }
            out.push(c);
        }
        out.into_iter().collect::<String>()
    };
    text.split_whitespace().map(word).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stutters_are_taken_out() {
        assert_eq!(tidy("O, Breeez,  wrrite an email and sccroll"), "O, Breez, write an email and scroll");
        // Real words stay as they are.
        let fine = "Hello, all books still add up to 1000 in Aachen, eerie llama: accept off egg, see";
        assert_eq!(tidy(fine), fine);
    }

    fn pack(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut t = tar::Builder::new(bzip2::write::BzEncoder::new(vec![], bzip2::Compression::fast()));
        for (name, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            t.append_data(&mut h, name, *data).unwrap();
        }
        t.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn only_the_two_files_come_out_of_the_archive() {
        let dir = std::env::temp_dir().join(format!("breeze-ears-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.tar.bz2");
        std::fs::write(&a, pack(&[("x/model.int8.onnx", b"m"), ("x/tokens.txt", b"tt"), ("x/run.exe", b"no")])).unwrap();
        unpack(&a, &dir).unwrap();
        let mut got: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        got.sort();
        assert_eq!(got, ["a.tar.bz2", "model.int8.onnx", "tokens.txt"]);
        assert!(!whole(&dir), "the sizes are wrong, so this is not the model");
        assert_eq!(digest(&dir.join("tokens.txt")).unwrap().len(), 64);
        for f in got {
            std::fs::remove_file(dir.join(f)).unwrap();
        }
        std::fs::remove_dir(&dir).unwrap();
    }
}
