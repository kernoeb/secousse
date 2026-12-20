//! `secousse.player`: libmpv drawing into an `NSOpenGLView`, as a native
//! component. Props: `channel` (a Twitch login) and `quality` (a variant
//! name such as `720p60`; best when absent). Events: `status` and `stats`.

use std::ffi::{c_char, c_int, c_void};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nsh_core::JsonValue;
use nsh_platform_macos::{
    ComponentContext, Components, NativeComponent,
    objc2::{
        msg_send,
        rc::{Allocated, Retained},
        runtime::{AnyClass, AnyObject},
    },
    objc2_app_kit::NSView,
    objc2_foundation::{NSPoint, NSRect, NSSize},
};
use serde_json::json;

use crate::mpv::{self, Handle, RenderContext};
use crate::proxy::now_ms;
use crate::{proxy, twitch};

pub const NAME: &str = "secousse.player";

pub fn register(components: &Components) {
    components.register(
        NAME,
        Rc::new(|context: ComponentContext| -> Box<dyn NativeComponent> {
            Box::new(Player::new(context))
        }),
    );
}

/// The mpv handle, shared with the threads that load and measure.
struct Core {
    mpv: Mutex<*mut Handle>,
    /// Bumped on every load, so a slow token fetch for an old channel
    /// does not replace a newer one.
    generation: AtomicU64,
}

// SAFETY: libmpv's client API is thread-safe; the mutex guards teardown.
unsafe impl Send for Core {}
// SAFETY: as above.
unsafe impl Sync for Core {}

impl Core {
    fn with<R>(&self, f: impl FnOnce(*mut Handle) -> R) -> Option<R> {
        let h = *self.mpv.lock().unwrap_or_else(|e| e.into_inner());
        (!h.is_null()).then(|| f(h))
    }
}

/// The GL side, only touched on the main thread.
struct Gl {
    view: Retained<AnyObject>,
    context: Retained<AnyObject>,
    render: std::cell::Cell<*mut RenderContext>,
    scheduled: AtomicBool,
}

// SAFETY: shared with mpv's thread only to be sent back to the main thread,
// where every field is used and the last reference is dropped.
unsafe impl Send for Gl {}
// SAFETY: as above.
unsafe impl Sync for Gl {}

struct Player {
    core: Arc<Core>,
    /// What NSH lays out: an NSOpenGLView, or a plain view mpv's Metal view joins.
    view: Retained<AnyObject>,
    /// OpenGL mode only: the GL side and the `Arc<Gl>` mpv's update callback reads.
    gl: Option<(Arc<Gl>, *mut Arc<Gl>)>,
    context: ComponentContext,
    channel: Option<String>,
    quality: Option<String>,
}

impl Player {
    fn new(context: ComponentContext) -> Self {
        let metal = std::env::var("SECOUSSE_VO").is_ok_and(|v| v == "metal");
        let (view, gl_context) = if metal { (make_plain_view(), None) } else {
            let (v, c) = make_gl_view();
            (v, Some(c))
        };
        // SAFETY: a fresh handle, configured before `mpv_initialize`.
        let h = unsafe {
            let h = mpv::mpv_create();
            assert!(!h.is_null(), "mpv_create failed");
            for (k, v) in [
                ("hwdec", "videotoolbox"),
                ("profile", "low-latency"),
                ("keep-open", "yes"),
                ("cache", "yes"),
                ("msg-level", "all=warn"),
                ("terminal", "yes"),
                // The mpv app's extras: Lua scripts, OSC, youtube-dl hook, user config.
                ("config", "no"),
                ("load-scripts", "no"),
                ("input-default-bindings", "no"),
            ] {
                mpv::set_option(h, k, v);
            }
            let start = std::env::var("SECOUSSE_START").unwrap_or_else(|_| "-3".into());
            mpv::set_option(h, "demuxer-lavf-o", &format!("live_start_index={start}"));
            // Live: no use keeping what already played (default 50 MiB).
            mpv::set_option(h, "demuxer-max-back-bytes", "4MiB");
            if metal {
                // mpv's Metal path (macvk) draws into our view on its own thread.
                let wid = Retained::as_ptr(&view) as usize as i64;
                mpv::set_option(h, "wid", &wid.to_string());
                let vo = std::env::var("SECOUSSE_RENDERER").unwrap_or_else(|_| "gpu-next".into());
                mpv::set_option(h, "vo", &vo);
                mpv::set_option(h, "gpu-context", "macvk");
            } else {
                mpv::set_option(h, "vo", "libmpv");
            }
            if std::env::var_os("SECOUSSE_FAST").is_some() {
                mpv::set_option(h, "profile", "fast");
            }
            if std::env::var_os("SECOUSSE_MUTE").is_some() {
                mpv::set_option(h, "mute", "yes");
            }
            let code = mpv::mpv_initialize(h);
            assert!(code >= 0, "mpv_initialize: {}", mpv::error(code));
            h
        };
        let gl = gl_context.map(|gl_context| {
            let gl = Arc::new(Gl {
                view: view.clone(),
                context: gl_context,
                render: std::cell::Cell::new(std::ptr::null_mut()),
                scheduled: AtomicBool::new(false),
            });
            // SAFETY: the GL context is current while mpv sets up its renderer.
            unsafe {
                let _: () = msg_send![&*gl.context, makeCurrentContext];
                let mut init = mpv::OpenGlInitParams {
                    get_proc_address: Some(get_proc_address),
                    get_proc_address_ctx: std::ptr::null_mut(),
                };
                let api = mpv::cstr("opengl");
                let renderer = mpv::cstr(&std::env::var("SECOUSSE_RENDERER").unwrap_or_else(|_| "gpu-next".into()));
                let mut params = [
                    mpv::RenderParam { kind: mpv::PARAM_API_TYPE, data: api.as_ptr() as *mut c_void },
                    mpv::RenderParam {
                        kind: mpv::PARAM_OPENGL_INIT_PARAMS,
                        data: (&raw mut init).cast(),
                    },
                    mpv::RenderParam { kind: mpv::PARAM_RENDERER, data: renderer.as_ptr() as *mut c_void },
                    mpv::RenderParam { kind: mpv::PARAM_INVALID, data: std::ptr::null_mut() },
                ];
                let mut render = std::ptr::null_mut();
                let code = mpv::mpv_render_context_create(&mut render, h, params.as_mut_ptr());
                assert!(code >= 0, "mpv_render_context_create: {}", mpv::error(code));
                gl.render.set(render);
            }
            let callback_ctx = Box::into_raw(Box::new(gl.clone()));
            // SAFETY: `callback_ctx` outlives the callback (freed after the
            // render context, in `Drop`).
            unsafe {
                mpv::mpv_render_context_set_update_callback(gl.render.get(), Some(on_update), callback_ctx.cast());
            }
            (gl, callback_ctx)
        });
        let core = Arc::new(Core { mpv: Mutex::new(h), generation: AtomicU64::new(0) });
        start_stats(core.clone(), context.clone());
        Self { core, view, gl, context, channel: None, quality: None }
    }

    fn load(&self) {
        let Some(channel) = self.channel.clone().filter(|c| !c.is_empty()) else { return };
        let quality = self.quality.clone();
        let core = self.core.clone();
        let context = self.context.clone();
        let generation = core.generation.fetch_add(1, Ordering::SeqCst) + 1;
        context.emit("status", json!({ "text": format!("Loading {channel}…") }));
        std::thread::spawn(move || {
            let variants = match twitch::variants(&channel) {
                Ok(v) => v,
                Err(e) => {
                    context.emit("status", json!({ "text": e.to_string() }));
                    return;
                }
            };
            if core.generation.load(Ordering::SeqCst) != generation {
                return;
            }
            let variant = quality
                .and_then(|q| variants.iter().find(|v| v.name == q).cloned())
                .unwrap_or_else(|| variants[0].clone());
            let proxy = proxy::get();
            proxy.reset();
            let url = proxy.playlist_url(&variant.url);
            if std::env::var_os("SECOUSSE_NO_VIDEO").is_none() {
                // SAFETY: a live handle, under the core's lock.
                core.with(|h| unsafe { mpv::command(h, &["loadfile", &url, "replace"]) });
            }
            let names: Vec<&str> = variants.iter().map(|v| v.name.as_str()).collect();
            context.emit(
                "status",
                json!({ "text": format!("{channel} · {}", variant.name), "variants": names }),
            );
        });
    }
}

impl NativeComponent for Player {
    fn view(&self) -> Retained<NSView> {
        // SAFETY: both modes make an NSView (or its NSOpenGLView subclass).
        unsafe { Retained::cast_unchecked(self.view.clone()) }
    }

    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        let value = value.and_then(|v| v.as_str()).map(str::to_owned);
        match name {
            "channel" => self.channel = value,
            "quality" => self.quality = value,
            _ => return,
        }
        self.load();
    }

    fn command(&mut self, name: &str, args: &JsonValue) {
        match name {
            "reload" => self.load(),
            "prefetch" => {
                let on = args.as_bool().unwrap_or(true);
                proxy::get().promote_prefetch.store(on, Ordering::Relaxed);
                self.load();
            }
            "mute" => {
                let on = if args.as_bool().unwrap_or(true) { "yes" } else { "no" };
                // SAFETY: a live handle, under the core's lock.
                self.core.with(|h| unsafe { mpv::set_property(h, "mute", on) });
            }
            _ => {}
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // SAFETY: the render context goes first, with its GL context current
        // and no callback left; then the callback's Arc; then the handle.
        if let Some((gl, callback_ctx)) = self.gl.take() {
            // SAFETY: the order described above, on the main thread.
            unsafe {
                let _: () = msg_send![&*gl.context, makeCurrentContext];
                let render = gl.render.replace(std::ptr::null_mut());
                mpv::mpv_render_context_set_update_callback(render, None, std::ptr::null_mut());
                mpv::mpv_render_context_free(render);
                drop(Box::from_raw(callback_ctx));
            }
        }
        let h = std::mem::replace(&mut *self.core.mpv.lock().unwrap_or_else(|e| e.into_inner()), std::ptr::null_mut());
        // Metal mode: mpv's VO waits on the main thread while it shuts down, so
        // destroy it elsewhere. The view it drew into is leaked to outlive it.
        std::mem::forget(self.view.clone());
        let h = SendPtr(h);
        std::thread::spawn(move || {
            let h = h;
            // SAFETY: no one else holds the handle any more.
            unsafe { mpv::mpv_terminate_destroy(h.0) };
        });
    }
}

struct SendPtr(*mut Handle);
// SAFETY: only moved to the thread that destroys it.
unsafe impl Send for SendPtr {}

/// A plain layer-backed view for mpv's own Metal view to join.
fn make_plain_view() -> Retained<AnyObject> {
    let class = AnyClass::get(c"NSView").expect("AppKit has NSView");
    // SAFETY: AppKit's documented API, on the main thread.
    unsafe {
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(16.0, 9.0));
        let view: Allocated<AnyObject> = msg_send![class, alloc];
        let view: Retained<AnyObject> = msg_send![view, initWithFrame: frame];
        let _: () = msg_send![&*view, setWantsLayer: true];
        view
    }
}

/// An `NSOpenGLView` with a 3.2 core, double-buffered, Retina-sized context.
fn make_gl_view() -> (Retained<AnyObject>, Retained<AnyObject>) {
    // NSOpenGLPFAOpenGLProfile, 3.2 core, DoubleBuffer, Accelerated, end.
    let attrs: [u32; 6] = [99, 0x3200, 5, 73, 0, 0];
    let pf_class = AnyClass::get(c"NSOpenGLPixelFormat").expect("AppKit has NSOpenGLPixelFormat");
    let view_class = AnyClass::get(c"NSOpenGLView").expect("AppKit has NSOpenGLView");
    // SAFETY: AppKit's documented API, on the main thread (components are
    // made there).
    unsafe {
        let pf: Allocated<AnyObject> = msg_send![pf_class, alloc];
        let pf: Retained<AnyObject> = msg_send![pf, initWithAttributes: attrs.as_ptr()];
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(16.0, 9.0));
        let view: Allocated<AnyObject> = msg_send![view_class, alloc];
        let view: Retained<AnyObject> = msg_send![view, initWithFrame: frame, pixelFormat: &*pf];
        let _: () = msg_send![&*view, setWantsBestResolutionOpenGLSurface: true];
        let _: () = msg_send![&*view, setWantsLayer: true];
        let context: Retained<AnyObject> = msg_send![&*view, openGLContext];
        // Wait for vsync on swap (NSOpenGLContextParameterSwapInterval).
        let one: i32 = 1;
        let _: () = msg_send![&*context, setValues: &one as *const i32, forParameter: 222isize];
        (view, context)
    }
}

const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    static _dispatch_main_q: u8;
    fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: unsafe extern "C" fn(*mut c_void));
}

unsafe extern "C" fn get_proc_address(_ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    // SAFETY: OpenGL.framework is linked, so its symbols are global.
    unsafe { dlsym(RTLD_DEFAULT, name) }
}

/// mpv has a new frame (any thread): draw it on the main thread, once.
unsafe extern "C" fn on_update(ctx: *mut c_void) {
    // SAFETY: `ctx` is the player's `Box<Arc<Gl>>`, alive while callbacks run.
    let gl = unsafe { &*ctx.cast::<Arc<Gl>>() };
    if gl.scheduled.swap(true, Ordering::AcqRel) {
        return;
    }
    let job = Box::into_raw(Box::new(gl.clone()));
    // SAFETY: the main queue runs `draw` once, which frees `job`.
    unsafe { dispatch_async_f((&raw const _dispatch_main_q).cast(), job.cast(), draw) };
}

unsafe extern "C" fn draw(job: *mut c_void) {
    // SAFETY: made by `on_update`, used once.
    let gl = unsafe { Box::from_raw(job.cast::<Arc<Gl>>()) };
    gl.scheduled.store(false, Ordering::Release);
    let render = gl.render.get();
    if render.is_null() {
        return;
    }
    // SAFETY: main thread; the render context is live (it is nulled before
    // it is freed, on this same thread).
    unsafe {
        if mpv::mpv_render_context_update(render) & mpv::UPDATE_FRAME == 0 {
            return;
        }
        let bounds: NSRect = msg_send![&*gl.view, bounds];
        let px: NSRect = msg_send![&*gl.view, convertRectToBacking: bounds];
        let _: () = msg_send![&*gl.context, makeCurrentContext];
        let _: () = msg_send![&*gl.context, update];
        let mut fbo = mpv::OpenGlFbo {
            fbo: 0,
            w: px.size.width as c_int,
            h: px.size.height as c_int,
            internal_format: 0,
        };
        let mut flip: c_int = 1;
        // Never hold the main thread until the frame's display time.
        let mut block: c_int = c_int::from(std::env::var_os("SECOUSSE_BLOCK").is_some());
        let mut params = [
            mpv::RenderParam { kind: mpv::PARAM_OPENGL_FBO, data: (&raw mut fbo).cast() },
            mpv::RenderParam { kind: mpv::PARAM_FLIP_Y, data: (&raw mut flip).cast() },
            mpv::RenderParam { kind: mpv::PARAM_BLOCK_FOR_TARGET_TIME, data: (&raw mut block).cast() },
            mpv::RenderParam { kind: mpv::PARAM_INVALID, data: std::ptr::null_mut() },
        ];
        mpv::mpv_render_context_render(render, params.as_mut_ptr());
        let _: () = msg_send![&*gl.context, flushBuffer];
        mpv::mpv_render_context_report_swap(render);
    }
}

/// Every half second: latency and playback health, as a `stats` event.
fn start_stats(core: Arc<Core>, context: ComponentContext) {
    // Keep the buffer's low point (it refills one 2 s segment at a time)
    // near `margin`: play a little fast while it stays above.
    let margin: f64 = std::env::var("SECOUSSE_MARGIN").ok().and_then(|m| m.parse().ok()).unwrap_or(0.6);
    std::thread::spawn(move || {
        let mut recent: std::collections::VecDeque<f64> = std::collections::VecDeque::new();
        let mut fast = false;
        loop {
            std::thread::sleep(Duration::from_millis(500));
            // SAFETY: a live handle, under the core's lock.
            let Some(stats) = core.with(|h| unsafe {
                let get = |name| mpv::get_property(h, name);
                json!({
                    "timePos": get("time-pos").and_then(|v| v.parse::<f64>().ok()),
                    "start": get("demuxer-start-time").and_then(|v| v.parse::<f64>().ok()),
                    "cache": get("demuxer-cache-duration").and_then(|v| v.parse::<f64>().ok()),
                    "width": get("video-params/w"),
                    "height": get("video-params/h"),
                    "fps": get("estimated-vf-fps"),
                    "hwdec": get("hwdec-current"),
                    "dropped": get("frame-drop-count"),
                    "decoderDropped": get("decoder-frame-drop-count"),
                    "bitrate": get("video-bitrate"),
                })
            }) else {
                return;
            };
            // mpv plays `cache` seconds before the end of what it received.
            let latency = match (proxy::get().received_end(), stats["cache"].as_f64()) {
                (Some(end), Some(cache)) => Some((now_ms() - end) / 1000.0 + cache),
                _ => None,
            };
            if let Some(cache) = stats["cache"].as_f64() {
                recent.push_back(cache);
                if recent.len() > 8 {
                    recent.pop_front();
                }
                let low = recent.iter().copied().fold(f64::INFINITY, f64::min);
                let want = margin >= 0.0 && recent.len() == 8 && low > margin + 0.25;
                if want != fast {
                    fast = want;
                    let speed = if fast { "1.05" } else { "1" };
                    // SAFETY: a live handle, under the core's lock.
                    core.with(|h| unsafe { mpv::set_property(h, "speed", speed) });
                }
            }
            let mut stats = stats;
            stats["fast"] = json!(fast);
            stats["latency"] = json!(latency);
            log::info!("stats {stats}");
            context.emit("stats", stats);
        }
    });
}

