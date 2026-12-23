//! This machine's microphone. It is open while a [`Recording`] lives, and no longer.
//!
//! macOS is asked through `cpal`. Linux runs the recorder the system has (`parecord`, else
//! `arecord`) and reads what it writes, so that building the app needs no sound libraries.

use std::any::Any;

/// Takes the sound from the thread that records, the samples of the channels interleaved. `None`:
/// the recording broke off.
pub type Hear = Box<dyn FnMut(Option<&[f32]>) + Send>;

/// An open microphone.
pub struct Recording {
    /// Samples a second, of one channel.
    pub rate: u32,
    pub channels: u16,
    /// Dropping it closes the microphone.
    pub open: Box<dyn Any>,
}

#[cfg(target_os = "macos")]
pub use mac::open;
#[cfg(not(target_os = "macos"))]
pub use recorder::open;

#[cfg(target_os = "macos")]
mod mac {
    use cpal::traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _};
    use cpal::{SampleFormat, SizedSample};

    use super::{Hear, Recording};

    // The web app's words.
    const NONE: &str = "No microphone found.";
    const REFUSED: &str = "Microphone access is required for voice input.";

    /// # Errors
    /// What to tell the user.
    pub fn open(hear: Hear) -> Result<Recording, String> {
        let device = cpal::default_host().default_input_device().ok_or(NONE)?;
        let config = device.default_input_config().map_err(|_| REFUSED)?;
        let (rate, channels) = (config.sample_rate(), config.channels());
        let stream = match config.sample_format() {
            SampleFormat::F32 => stream(&device, config.config(), hear, |sample: f32| sample),
            SampleFormat::I16 => stream(&device, config.config(), hear, |sample: i16| {
                f32::from(sample) / 32_768.0
            }),
            _ => return Err("Could not start voice recording.".to_owned()),
        };
        let stream = stream.map_err(|_| REFUSED)?;
        stream.play().map_err(|_| REFUSED)?;
        Ok(Recording {
            rate,
            channels,
            open: Box::new(stream),
        })
    }

    fn stream<T: SizedSample + Send + 'static>(
        device: &cpal::Device,
        config: cpal::StreamConfig,
        hear: Hear,
        sample: fn(T) -> f32,
    ) -> Result<cpal::Stream, cpal::Error> {
        // Both callbacks tell the same ear.
        let hear = std::sync::Arc::new(std::sync::Mutex::new(hear));
        let broken = std::sync::Arc::clone(&hear);
        let mut samples = Vec::new();
        device.build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                samples.clear();
                samples.extend(data.iter().map(|one| sample(*one)));
                if let Ok(mut hear) = hear.lock() {
                    hear(Some(&samples));
                }
            },
            move |_| {
                if let Ok(mut hear) = broken.lock() {
                    hear(None);
                }
            },
            None,
        )
    }
}

#[cfg(not(target_os = "macos"))]
mod recorder {
    use std::io::{ErrorKind, Read as _};
    use std::process::{Child, Command, Stdio};

    use super::{Hear, Recording};
    use crate::dictation::RATE;

    /// Each writes 16 kHz, one channel, signed 16-bit little-endian, to its output.
    const RECORDERS: [(&str, &[&str]); 2] = [
        (
            "parecord",
            &[
                "--raw",
                "--rate=16000",
                "--channels=1",
                "--format=s16le",
                // Without it the sound comes seconds late.
                "--latency-msec=30",
            ],
        ),
        (
            "arecord",
            &["-q", "-t", "raw", "-f", "S16_LE", "-r", "16000", "-c", "1"],
        ),
    ];

    const NONE: &str = "No program to record with was found. Install pulseaudio-utils (parecord) \
                        or alsa-utils (arecord).";

    struct Running(Child);

    impl Drop for Running {
        fn drop(&mut self) {
            // It ends the reading thread too, whose pipe closes.
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// # Errors
    /// What to tell the user.
    pub fn open(mut hear: Hear) -> Result<Recording, String> {
        for (program, arguments) in RECORDERS {
            let mut command = Command::new(program);
            command.args(arguments);
            match run(command, hear) {
                Ok(recording) => return Ok(recording),
                Err((error, unused)) if error.kind() == ErrorKind::NotFound => hear = unused,
                Err((error, _)) => {
                    return Err(format!("Could not start voice recording: {error}"));
                }
            }
        }
        Err(NONE.to_owned())
    }

    /// The recorder `command`, heard. `hear` comes back when it does not start.
    fn run(mut command: Command, mut hear: Hear) -> Result<Recording, (std::io::Error, Hear)> {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => return Err((error, hear)),
        };
        let pipe = child.stdout.take();
        let running = Running(child);
        let Some(mut pipe) = pipe else {
            return Err((std::io::Error::other("it has no output"), hear));
        };
        std::thread::spawn(move || {
            let mut bytes = [0; 4096];
            // The first byte of a sample whose second is still to come.
            let mut held = 0;
            let mut samples = Vec::new();
            loop {
                let read = match pipe.read(&mut bytes[held..]) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => held + read,
                };
                let (whole, _) = bytes[..read].as_chunks::<2>();
                samples.clear();
                let sample = |two: &[u8; 2]| f32::from(i16::from_le_bytes(*two)) / 32_768.0;
                samples.extend(whole.iter().map(sample));
                held = read % 2;
                if held == 1 {
                    bytes[0] = bytes[read - 1];
                }
                hear(Some(&samples));
            }
            hear(None);
        });
        Ok(Recording {
            rate: RATE,
            channels: 1,
            open: Box::new(running),
        })
    }

    #[cfg(test)]
    mod tests {
        use std::sync::mpsc;
        use std::time::Duration;

        use super::*;

        fn heard(script: &str) -> (Recording, mpsc::Receiver<Option<Vec<f32>>>) {
            let (tell, told) = mpsc::channel();
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            let hear: Hear = Box::new(move |sound| {
                let _ = tell.send(sound.map(<[f32]>::to_vec));
            });
            let recording = run(command, hear).map_err(|(error, _)| error);
            (recording.expect("a shell"), told)
        }

        /// The samples of a recorder, split wherever its writes were.
        #[test]
        fn a_recorders_bytes_are_samples_and_its_end_is_told() {
            let (_recording, told) = heard(r"printf '\000\100\000'; printf '\300\001\000'");
            let mut samples = Vec::new();
            while let Some(more) = told.recv_timeout(Duration::from_secs(30)).expect("sound") {
                samples.extend(more);
            }
            assert_eq!(samples, [0.5, -0.5, 1.0 / 32_768.0]);
        }

        #[test]
        fn dropping_the_recording_ends_the_recorder() {
            // It would write for ever.
            let (recording, told) = heard("exec cat /dev/zero");
            told.recv_timeout(Duration::from_secs(30)).expect("sound");
            drop(recording);
            while told
                .recv_timeout(Duration::from_secs(30))
                .expect("its end")
                .is_some()
            {}
        }
    }
}
