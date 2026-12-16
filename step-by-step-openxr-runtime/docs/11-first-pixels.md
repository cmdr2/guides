# 11. The first pixels

At the end of [chapter 10](10-swapchains.md) the application draws a triangle into textures the runtime created, releases the images, and the runtime does nothing with them. The frame ends with no layers, so there is nothing to show and nothing is shown.

This chapter makes the runtime read the images it was handed. At the end of every frame it copies the released images out of OpenGL and writes them to PNG files. The runtime has no display and no compositor yet, so a file is the closest thing to a picture it can make, and it is enough to see that the whole chain works: the runtime's texture, the application's triangle, and back again.

## Reading the released images

An image reaches the runtime when the application releases it. `xrReleaseSwapchainImage` records the image, and the frame that is submitted after that is where the runtime gets to look at it. So the reading happens in `xrEndFrame`, after the frame has been checked.

First, the swapchain has to remember whether anything was released since the runtime last looked, because a frame may submit a swapchain that was not drawn into. Add a flag to `State` in `src/swapchain.rs`:

```rust
    /// Set when an image was released since the runtime last read the swapchain.
    fresh: bool,
```

set it to `false` where the state is created:

```rust
                released: None,
                fresh: false,
```

and to `true` when the application releases an image:

```rust
    state.released = Some(index);
    state.fresh = true;
    xr::Result::SUCCESS
```

Then `Swapchain` gets a way to take that release, which clears the flag so the next frame does not read the same image again:

```rust
    /// Takes the image the application released since the runtime last looked, if there is one.
    fn take_release(&self) -> Option<usize> {
        let mut state = self.state.lock().unwrap();
        if !state.fresh {
            return None;
        }
        state.fresh = false;
        state.released
    }
```

A new function in the same file collects the images of a frame:

```rust
/// Reads back the images the session's swapchains released since the last frame.
///
/// A finished frame does not name its images yet, because it carries no composition layers. Until
/// it does, the runtime takes whatever the application released, in whatever order the registry
/// returns the session's swapchains from. That is why the written files are numbered, and why the
/// number does not fix which eye it is.
pub fn take_frame_images(session: xr::Session) -> Vec<Image> {
    let swapchains = SWAPCHAINS.select(|swapchain| swapchain.session == session);

    let mut images = Vec::new();
    for swapchain in swapchains {
        let Some(index) = swapchain.take_release() else {
            continue;
        };
        let mut image = Image::new(swapchain.width, swapchain.height);
        graphics::read_texture(
            swapchain.textures[index],
            swapchain.width,
            swapchain.height,
            &mut image.pixels,
        );
        images.push(image);
    }
    images
}
```

with `Image` added to the imports at the top of `src/swapchain.rs`:

```rust
use crate::graphics::{self, Graphics, Image};
```

`select` is a new method on `Registry` in `src/utils.rs`, below `remove_all`. It copies out every object that matches, so the caller can work on the collection without the registry lock held:

```rust
    /// Every object that matches, copied out of the registry, for the calls that work on a whole
    /// collection. The lock is not held while the caller uses them.
    pub fn select(&self, mut matches: impl FnMut(&T) -> bool) -> Vec<Arc<T>> {
        self.objects
            .lock()
            .unwrap()
            .values()
            .filter(|object| matches(object))
            .cloned()
            .collect()
    }
```

At the end of `xrEndFrame` in `src/session.rs`, in place of the log line that stood there, the session lock is released and the images are read:

```rust
    drop(state);

    // A finished frame does not name its images yet, because it carries no layers. Until it does,
    // the runtime reads back whatever the application released, and the output writes it out.
    let images = swapchain::take_frame_images(session);
    graphics::present(&images);

    log::debug!(
        "xrEndFrame: display time {}, {} layers, {} images",
        end_info.display_time.as_nanos(),
        end_info.layer_count,
        images.len()
    );
    xr::Result::SUCCESS
```

The lock is dropped first because reading a texture is not instant, and other threads calling into the session should not wait for it. The images are read on the thread the application called `xrEndFrame` from, which is the thread its OpenGL context is current on, which is the whole reason the runtime never needed the context handles out of the graphics binding.

## Turning images into files

The images are out of OpenGL and in memory. That is what the output is for, and it lives in `src/graphics.rs`. Its imports gain `Path`, `PathBuf`, `LazyLock` and `Mutex`, and the module doc mentions the output as well:

```rust
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
```

The code:

```rust
/// One image of a frame, in memory, eight bits per channel.
pub struct Image {
    pub width: u32,
    pub height: u32,
    /// RGBA, rows top to bottom, four bytes per pixel, no padding between rows.
    pub pixels: Vec<u8>,
}

impl Image {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![0; (width as usize) * (height as usize) * 4],
        }
    }
}

/// The output the runtime uses, made once from the environment when the first frame arrives.
static OUTPUT: LazyLock<Mutex<Output>> = LazyLock::new(|| Mutex::new(Output::from_env()));

struct Output {
    directory: PathBuf,
    /// How many frames to write, so that a run that is left going does not fill the disk. Zero
    /// turns the files off, which is the quickest way to see the frame loop at full speed.
    limit: u64,
    written: u64,
}

impl Output {
    fn from_env() -> Self {
        let directory = std::env::var_os("XR_OUTPUT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("output"));
        let limit = std::env::var("XR_OUTPUT_LIMIT")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(10);

        if let Err(error) = std::fs::create_dir_all(&directory) {
            log::error!("output: cannot create {}: {error}", directory.display());
        }

        Self {
            directory,
            limit,
            written: 0,
        }
    }

    fn present(&mut self, images: &[Image]) {
        if self.written >= self.limit {
            if self.written == self.limit {
                log::info!(
                    "output: {} frames written, the rest are dropped",
                    self.limit
                );
                // One past the limit is enough to know the message has been logged.
                self.written += 1;
            }
            return;
        }

        // The number of frames written so far is also the number in the file name.
        let index = self.written;
        self.written += 1;

        for (eye, image) in images.iter().enumerate() {
            let path = self.directory.join(format!("frame-{index:06}-{eye}.png"));
            match write_png(&path, image) {
                Ok(()) => log::debug!(
                    "output: {} ({}x{})",
                    path.display(),
                    image.width,
                    image.height
                ),
                Err(error) => log::error!("output: cannot write {}: {error}", path.display()),
            }
        }
    }
}

fn write_png(path: &Path, image: &Image) -> Result<(), Box<dyn std::error::Error>> {
    let file = std::fs::File::create(path)?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    // The pixels are colour managed, so say so instead of leaving the viewer to guess.
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    // The pictures are mostly flat colour, so the fast setting already compresses them well.
    // Waiting for the small files a slow setting would give is time the frame loop does not have.
    encoder.set_compression(png::Compression::Fast);

    let mut writer = encoder.write_header()?;
    writer.write_image_data(&image.pixels)?;
    Ok(())
}

/// Hands the images of one finished frame to the output.
pub fn present(images: &[Image]) {
    OUTPUT.lock().unwrap().present(images);
}
```

The output numbers the files itself, because it is the only place that knows how many it has written. Two knobs, both from the environment:

- `XR_OUTPUT_DIR` is where the files go, `output` by default.
- `XR_OUTPUT_LIMIT` is how many frames to write, ten by default, and `0` turns writing off.

!!! Warning "Tech Debt"

    The runtime reads back whatever the application released, because a frame with no layers does not say which image belongs to which view. The images come out in the order the swapchain map returns them, so the number in a file name does not fix which eye it is, and the two can swap numbers between runs. That is the next chapter's job. Until then nothing here checks that the two images come from the same frame or that the application submitted them at all.

## Dependencies

Add `png` to the dependencies in `Cargo.toml`:

```toml
[dependencies]
env_logger = "0.11"
log = "0.4"
openxr-sys = "0.14"
png = "0.18"
```

Compressing a 2064 by 2208 image in a debug build takes about a sixth of a second, which is longer than a frame interval. Dependencies can be optimized separately, so add this to the bottom of `Cargo.toml`:

```toml
# Dependencies are built optimized even in a debug build. Compressing a PNG at the panel's
# resolution is slow enough when unoptimized that it would dominate the frame loop.
[profile.dev.package."*"]
opt-level = 2
```

## Build and test

`test.py` does not change. Build and run:

```bash
cargo build
python test.py
```

You should see:

```
OpenGL: 3.3.0 NVIDIA 592.00
state: IDLE at 1000000000ns
state: READY at 1000008900ns
state: SYNCHRONIZED at 1000115200ns
state: VISIBLE at 1000116000ns
state: FOCUSED at 1000116600ns
swapchain formats: ['0x8c43']
swapchain 0: 2064x2208, textures [1, 2, 3]
swapchain 1: 2064x2208, textures [4, 5, 6]
frame 0: display time 1011111101
frame 1: display time 1222222210
frame 2: display time 1466666652
frame 3: display time 1711111094
frame 4: display time 1944444425
state: STOPPING at 2174863000ns
state: IDLE at 2174972300ns
state: EXITING at 2174973100ns
ok
```

The texture names are the driver's, so they differ from machine to machine, and the OpenGL version line says whatever your driver reports.

The five frames are about 200 milliseconds apart, not 11. The frame loop is still throttling at 90 Hz, but the runtime spends longer than that writing two 2064 by 2208 PNGs at the end of every frame, so each frame misses the next interval and starts at the one after it. Set `XR_OUTPUT_LIMIT=0` and the display times fall back to one period apart.

```bash
ls output
```

```
frame-000000-0.png  frame-000000-1.png
frame-000001-0.png  frame-000001-1.png
...
```

The `-0` and `-1` are the two eyes, but which eye gets which number is not fixed. With no layers the runtime has no view to name them by, so the number follows the order the swapchain map happens to return. The two files can swap numbers from one run to the next.

Open one. It is orange on dark blue, with a triangle at the angle the shader was given, and the two eyes are tinted differently. The application drew it into a texture the runtime created, and the runtime read it back and wrote it out.

!!! Tip

    Change the colour in the fragment shader and run again. Nothing in the runtime knows what a triangle is, and the pictures change anyway: that is the shape of the contract. The runtime hands out images, and what is in them is the application's business.

## Rules that will matter later

- **The runtime owns the image between release and the next acquire.** That is why the reading happens in `xrEndFrame`, after the release, and not while the application is drawing.
- **The format has to match on the way out.** The runtime interprets the image as the format it handed out. Reading back as `GL_RGBA` when the texture is sRGB is fine, because the bytes are the same; treating them as linear would not be.
- **A dump of every released image is not a compositor.** With no layers the runtime cannot know the view, the pose or the frame's contents, so it guesses and numbers files. When layers arrive, the frame names its images and the guess goes away.

## What is still missing

The pictures are real, but the runtime does not know what they are. It has two images with no idea which is the left eye, where the eye was pointing, or what its field of view is, so it cannot compose them, and it cannot put anything in front of the user except a file. The next chapter adds reference spaces, `xrLocateViews` and projection layers: the three things a frame needs before it can say what it means.
