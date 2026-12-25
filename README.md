# Video Mic

Make your mic sound like an edited video in every Linux app: Discord, Meet, Zoom, OBS and anything else that uses your default mic. It removes background noise, clears up your voice and keeps the volume even, live.

<img src="assets/screenshot.png" width="400" alt="The Video Mic window: mic picker, level meters, presets and sound sliders">

- **Nothing to set up in your apps.** Leave them on the default mic. When you plug in a headset, the sound follows it.
- **Changes apply instantly**, even in the middle of a call.
- **Set level for me:** talk for 6 seconds and it sets the right volume for that mic.
- **Hear yourself:** record a short clip and compare it with and without the effect.
- **Presets**, including your own.
- **Works with the window closed**, and starts when you log in.
- **Private:** all processing happens on your computer. Nothing is uploaded.

## Install

You need PipeWire, **WirePlumber 0.5 or newer** and systemd. That means Arch, Fedora 40+, Debian 13+ or Ubuntu 24.10+. Ubuntu 24.04 is too old.

```bash
curl -fLO https://raw.githubusercontent.com/Youssef3id/video-mic/main/install.sh
bash install.sh
```

It installs into your home folder. It uses `sudo` only if the `swh-plugins` package is missing, and shows the command first.

**Arch package:** download [`packaging/PKGBUILD`](packaging/PKGBUILD) into an empty folder and run `makepkg -si`.

**From source** (Rust 1.95+):

```bash
git clone https://github.com/Youssef3id/video-mic
cd video-mic
./install.sh --build
```

## Use

Open **Video Mic** from your app menu, or use the terminal. These commands work well as keyboard shortcuts:

```bash
video-mic on
video-mic off
video-mic toggle
video-mic preset "Natural"
video-mic status
```

| Slider | What it does |
|---|---|
| Noise removal | How much background noise is removed |
| Body | Warmth in the low part of the voice |
| Clarity | How crisp words sound |
| Evenness | Brings loud and quiet words closer together |
| Loudness | How loud other people hear you |

Double-click a slider to reset it. **More controls** has the finer settings.

## Good to know

- It adds about 30 ms of delay, and uses roughly a fifth of one CPU core on a laptop while an app is using the mic.
- While the window is open it listens to the mic to show the levels, so your desktop may show the mic as in use.
- Turn it off when recording audio you plan to process later, or it will be processed twice.
- Turn off noise suppression in your call app if your voice sounds thin or cuts out.

## Uninstall

```bash
bash install.sh --remove
```

If you installed the Arch package, run `video-mic remove` and then `sudo pacman -R video-mic`.

## How it works

Video Mic writes a PipeWire filter chain and marks it as a WirePlumber *smart filter*, which places it between the default mic and the apps using it:

noise removal → low cut → EQ → voice boost → compressor → limiter

The window changes that filter while it runs. It is not in the audio path itself.

Files it creates:

- `~/.config/pipewire/filter-chain.conf.d/video-mic.conf`
- `~/.config/systemd/user/filter-chain.service.d/video-mic.conf`
- `~/.config/video-mic/settings.json`

## Credits

- Noise removal: [DeepFilterNet](https://github.com/Rikorose/DeepFilterNet)
- Compressor and limiter: Steve Harris' [swh-plugins](https://github.com/swh/ladspa) (GPL, installed separately)
- Window: [egui](https://github.com/emilk/egui)

## License

[MIT](LICENSE)
