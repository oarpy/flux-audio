# flux-audio

A small PipeWire audio processor for the [Flux](https://github.com/oarpy/flux) shell. It replaces EasyEffects and depends only on PipeWire.

It creates a virtual output called **Flux** (`flux_sink`), processes everything sent to it and plays the result on your real output device. The shell talks to it over a local socket, so changing a setting is instant.

<p align="center">
  <img src="docs/overview.svg" alt="Apps play into the Flux sink, flux_output runs the equalizer, the stereo tools, the compressor and the limiter and plays on the default output, while voice chat apps go straight to the device; below, the response of the ten-band equalizer for the gains 4 3 1 0 -1 -2 0 2 3 2" width="860">
</p>

The equalizer curve is computed with the daemon's own filters at 48 kHz: ten peaking filters with
a Q of 1, in series, so neighbouring bands add up.

## Features

- 10-band equalizer (32 Hz to 16 kHz, peaking filters, Q 1)
- Balance, mono and channel swap
- Compressor and look-ahead limiter in two modes, balanced and night
- Dynamic EQ, an adaptive tonal balance that follows the music
- Global bypass
- A spectrum visualizer for the shell, a port of [cava](https://github.com/karlstav/cava)

The daemon leaves your default output alone. Like EasyEffects, it moves each app's playback stream onto its sink and plays the processed result on whatever the default output is, so choosing another output moves the processed audio there. When the output device disappears, the daemon waits for the session manager to pick the next default instead of guessing, and if Flux itself is selected as the default it plays on the highest-priority real output. A stream that names another device, or one you move to another device yourself, is left where it is. When the daemon stops, apps go back to the default output.

### Voice chat apps

Voice chat apps are not processed and play directly on the output device. When you share your screen with audio, the share captures each app's playback but leaves out the voice chat app itself, so the people you are talking to do not hear their own voices. The processed mix contains every routed app, so a voice chat app routed through it would be captured inside the mix and sent back to them.

The daemon skips a playback stream when its `application.name` or `application.process.binary` is one of the following, ignoring case, spaces and punctuation:

| App | Names |
| --- | --- |
| Discord | `Discord`, `DiscordPTB`, `DiscordCanary`, and its voice engine, `WEBRTC VoiceEngine` |
| Discord clients | `Vesktop`, `Equibop`, `Legcord`, `ArmCord`, `WebCord` |
| Zoom | `zoom`, and its voice engine, `ZOOM VoiceEngine` |
| Microsoft Teams | `Teams for Linux` |

It also skips any stream whose `media.role` is `Communication` or `phone`, which apps set on call audio.

Every stream from these apps is skipped, including music or video played in them. The decision is made once, when the stream appears, so a stream never moves while it plays. To process one anyway, move it to **Flux** yourself, for example in pavucontrol.

Telegram calls and calls in a browser are still processed. Their call audio cannot be told apart from their other playback.

## Usage

```
flux-audio daemon          run in the foreground
flux-audio start           start in the background unless already running, wait until it answers
flux-audio ctl <command>   send one command and print the reply
flux-audio visualizer      print spectrum frames, see below
flux-audio version         print the version
```

Without arguments it prints the usage and exits with status 64.

### Commands

| Command | Arguments |
| --- | --- |
| `set` | 10 band gains in dB, balance (-1 to 1), mono, swap, dynamics (`off`, `balanced`, `night`), bypass, and optionally dynamic EQ |
| `eq` | 10 band gains in dB |
| `band` | band number (1 to 10) and gain in dB |
| `balance` | -1 to 1 |
| `mono`, `swap`, `bypass`, `dyneq` | `1`/`0` or `true`/`false` |
| `dynamics` | `off`, `balanced` or `night` |
| `get` | prints the current settings as a `set` line |
| `status` | prints the sink, the current output device, the number of routed streams, the underrun count and the settings |
| `ping` | answers `ok` |
| `quit` | stops the daemon |

Every change replies `ok` or `error`. Example:

```bash
flux-audio ctl set 2 1 0 0 0 0 0 1 2 3 0 0 0 off 0 1
```

### Files

| Path | Content |
| --- | --- |
| `$XDG_RUNTIME_DIR/flux-audio.sock` | control socket |
| `$XDG_STATE_HOME/flux/audio.state` | last settings, restored on start |
| `$XDG_STATE_HOME/flux/audio.log` | log of the background daemon |
| `$XDG_RUNTIME_DIR/flux/audio-target` | name and PipeWire id of the real output device |

## Visualizer

`flux-audio visualizer` captures the default output and prints the spectrum as one JSON array of bar heights from 0 to 1 per line:

```
[0.12,0.31,0.86,1,0.44,0]
```

It runs on its own, separately from the daemon, and does no work unless something reads it: the shell starts it while music plays and stops it afterwards. A frame equal to the previous one is not printed. When the audio goes silent, the bars fall, a single frame of zeros is printed and the visualizer sleeps until sound returns. Its capture stream is passive, so it never keeps an output device awake.

The processing is a port of cava 1.0.0: two Hann-windowed FFTs (8192 points below 100 Hz, 4096 above), bars spaced logarithmically between the cutoffs, gravity falloff, integral smoothing and automatic sensitivity, followed by cava's equalizer, monstercat smoothing and channel layout. With the same settings, the bars match cava's raw output. The options match cava's processing settings:

| Option | Default | cava setting |
| --- | --- | --- |
| `--bars N` | 64 | `bars`, even in stereo |
| `--framerate N` | 60 | `framerate` |
| `--sensitivity N` | 100 | `sensitivity` in percent, applied on top of autosens as in cava 1.0.0 |
| `--autosens 0\|1` | 1 | `autosens` |
| `--noise-reduction N` | 77 | `noise_reduction`, 0 to 100 |
| `--lower-cutoff HZ`, `--higher-cutoff HZ` | 50, 8000 | `lower_cutoff_freq`, `higher_cutoff_freq` |
| `--channels stereo\|mono` | stereo | `channels`: stereo mirrors the left channel on the left half and the right channel on the right half, with the bass in the centre |
| `--mono-option average\|left\|right` | average | `mono_option` |
| `--reverse 0\|1` | 0 | `reverse` |
| `--monstercat N`, `--waves 0\|1` | 0, 0 | `monstercat`, `waves` |
| `--eq LIST` | off | the `[eq]` section, as comma separated gains |
| `--source NAME` | auto | `source`: `auto` (default output), `auto_input`, a node name or `<sink>.monitor` |
| `--sample-rate N` | 48000 | `sample_rate` |

`flux-audio visualizer --help` lists them. Invalid options exit with status 64, and a lost PipeWire connection with status 1.

## Dynamic EQ

The dynamic EQ listens to the last few seconds of audio and gently moves the tonal balance toward the typical balance of commercial recordings. It replaces the manual equalizer while it is on. It leaves well balanced music alone, never changes loudness and never touches the extreme bass or treble, where there is no reliable reference.

1. **Analysis.** A 16384-point FFT (about 170 ms hops) measures the stereo input in one-third-octave bands from 40 Hz to 16 kHz.
2. **Gating.** Following ITU-R BS.1770, blocks below -70 dB are ignored, and so are blocks more than 10 dB below the running average.
3. **Averaging.** The spectrum is averaged over about 8 seconds, shortening to 1.5 seconds when the content changes sharply, for example at a track change.
4. **Target.** Each band is compared with a target slope of -2.5 dB per octave. Only the shape matters, not the absolute level.
5. **Correction.** The difference passes through a smooth deadzone and a partial-strength correction, then through asymmetric limits.
6. **Realization.** Seventeen peaking filters, a half-octave apart, are fitted by regularized least squares so their combined response matches the wanted curve.
7. **Loudness.** A K-weighted makeup gain keeps the perceived loudness unchanged.
8. **Safety.** A look-ahead limiter at -0.1 dBFS only catches overs.

| Setting | Value | Basis |
| --- | --- | --- |
| Target slope | -2.5 dB per octave band | Average spectra of popular recordings fall at about 5 to 6 dB per octave in power density between 100 Hz and 10 kHz, 2 to 3 dB per octave in octave bands (Pestana et al., AES 135th Convention, 2013; Adrian and Bitzer, DAGA 2014). |
| Correction range | 100 Hz to 10 kHz, fading out to 50 Hz and 16 kHz | The range the published measurements cover. |
| Deadzone | 2.5 dB | Listeners detect narrow spectral changes from about 1 to 3 dB and wider ones from 3 to 6 dB. |
| Strength | 50% | A track's departure from the average is partly intentional. |
| Cut limit | 6 dB | Cuts are harder to hear than boosts. |
| Boost limit | 3 dB | Boosts are easier to notice, cost headroom and lift noise. |
| Bass preference | +1 dB below 80 Hz, fading to 0 at 250 Hz | A listening preference: studies on headphone and speaker targets favor a gentle bass lift. |
| Gate | -70 dB absolute, -10 dB relative | ITU-R BS.1770 gating. |
| Averaging | 8 s steady, 1.5 s on change | Longer than the 3 s EBU R128 short-term window, so drum fills do not move the balance. |
| Loudness match | K-weighted | ITU-R BS.1770 K-weighting. |

The constants are at the top of `DynamicEq` in `src/dsp/dynamic_eq.rs`.

## Building

flux-audio is written in Rust, with a small C file (`csrc/pipewire.c`) over PipeWire's inline
functions, so it needs no libclang. On Arch Linux:

```bash
sudo pacman -S --needed base-devel rust pipewire
cargo build --release
cargo test
packaging/stage.sh /tmp/stage   # lays out usr/bin and the licence
```

`packaging/arch/PKGBUILD` builds the Arch package from a release tag (`makepkg -si` in that folder).

The `eval` example runs the dynamic EQ over real music and reports how far it moved the balance:

```bash
ffmpeg -i track.mp3 -f f32le -ac 2 -ar 48000 - | cargo run --release --example eval
```

## Releases

Pushing a `v*` tag that matches the version in `Cargo.toml` tests and builds an `x86_64` binary on
Arch Linux and publishes it with a `SHA256SUMS` file. The archive holds `usr/bin/flux-audio` and the
license.

## License

AGPL-3.0-only. The visualizer in `src/dsp/visualizer.rs` is ported from cava, MIT, Copyright (c) 2022 Karl Stavestrand; the notice is kept in that file.
