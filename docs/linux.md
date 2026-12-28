# Linux packages

On Ubuntu 24.04, install the build tools before installing Rust through [rustup](https://rustup.rs/).

```sh
sudo apt-get install build-essential ca-certificates curl git pkg-config python3
```

The native window needs a desktop session and a graphics driver. The window and graphics libraries load at runtime. [Winit features](https://docs.rs/crate/winit/0.30.13/features) [Vulkan loader](https://docs.rs/ash/0.38.0+1.3.281/ash/#getting-started)

| Desktop or driver | Packages for a minimal installation |
| --- | --- |
| X11 | `libx11-6 libx11-xcb1 libxcursor1 libxi6 libxkbcommon-x11-0` |
| Wayland | `libwayland-client0 libwayland-cursor0 libwayland-egl1 libxkbcommon0` |
| Vulkan | `libvulkan1` and your driver's Vulkan implementation, such as `mesa-vulkan-drivers` for Mesa |
| Mesa OpenGL | `libegl1 libegl-mesa0` |
