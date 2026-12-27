//! The chat's emotes on Android. Each keeps its own speed, but they all change
//! on the beats of one clock: Android's own moving pictures redraw the whole
//! screen at its full speed, which cost more than the video.

use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use image::AnimationDecoder;
use nsh::jni::JNIEnv;
use nsh::jni::objects::{GlobalRef, JValue};
use nsh::proxy::{self, Proxy};
use nsh::{ComponentContext, Components, NativeComponent};
use serde_json::{Value, json};

type Jni<T> = nsh::jni::errors::Result<T>;

pub const NAME: &str = "secousse.emote";
/// Milliseconds between two steps of the clock.
const STEP: i64 = 33;
/// The same once no emote has changed in sight for a second.
const REST: i64 = 250;
/// What the decoded emotes may take, past those in the chat.
const KEPT: usize = 48 << 20;
/// Downloads at once.
const WORKERS: u8 = 3;
/// In the app's cache: the files as they came.
pub const FOLDER: &str = "emotes";

struct Emote {
    /// Each picture, and when it ends in the loop.
    frames: Vec<(GlobalRef, u64)>,
    size: (u32, u32),
    bytes: usize,
}

struct Placed {
    context: ComponentContext,
    view: GlobalRef,
    url: String,
    shown: Option<usize>,
}

#[derive(Default)]
struct Stage {
    placed: HashMap<u64, Placed>,
    next: u64,
    emotes: HashMap<String, Option<Arc<Emote>>>,
    ticking: bool,
    /// When an emote last changed, and whether the clock slowed down since.
    changed: i64,
    resting: bool,
    wanted: VecDeque<String>,
    workers: u8,
}

impl Stage {
    /// Too many are kept: those of no line go.
    fn trim(&mut self) {
        let used: usize = self.emotes.values().flatten().map(|e| e.bytes).sum();
        if used > KEPT {
            let placed: std::collections::HashSet<&str> = self.placed.values().map(|p| p.url.as_str()).collect();
            self.emotes.retain(|url, e| e.is_none() || placed.contains(url.as_str()));
        }
    }
}

fn stage() -> MutexGuard<'static, Stage> {
    static STAGE: OnceLock<Mutex<Stage>> = OnceLock::new();
    STAGE.get_or_init(Mutex::default).lock().unwrap_or_else(PoisonError::into_inner)
}

struct Clock {
    handler: GlobalRef,
    tick: Proxy,
}
static CLOCK: OnceLock<Clock> = OnceLock::new();

fn start_clock(env: &mut JNIEnv<'_>) -> Jni<()> {
    if CLOCK.get().is_none() {
        let looper = env.call_static_method("android/os/Looper", "getMainLooper", "()Landroid/os/Looper;", &[])?.l()?;
        let handler = env.new_object("android/os/Handler", "(Landroid/os/Looper;)V", &[JValue::Object(&looper)])?;
        let tick = proxy::implement(env, &["java.lang.Runnable"], |env, _, _| {
            // The next line with an emote starts it again.
            step(env).inspect_err(|_| stage().ticking = false)?;
            Ok(None)
        })?;
        let _ = CLOCK.set(Clock { handler: env.new_global_ref(handler)?, tick });
    }
    let mut s = stage();
    if !s.ticking || s.resting {
        s.ticking = true;
        s.resting = false;
        drop(s);
        later(env, 0)?;
    }
    Ok(())
}

fn later(env: &mut JNIEnv<'_>, ms: i64) -> Jni<()> {
    if let Some(c) = CLOCK.get() {
        env.call_method(c.handler.as_obj(), "removeCallbacks", "(Ljava/lang/Runnable;)V", &[JValue::Object(c.tick.as_obj())])?;
        env.call_method(c.handler.as_obj(), "postDelayed", "(Ljava/lang/Runnable;J)Z", &[JValue::Object(c.tick.as_obj()), JValue::Long(ms)])?;
    }
    Ok(())
}

fn step(env: &mut JNIEnv<'_>) -> Jni<()> {
    let now = env.call_static_method("android/os/SystemClock", "uptimeMillis", "()J", &[])?.j()?;
    let mut s = stage();
    if s.placed.is_empty() {
        s.ticking = false;
        return Ok(());
    }
    let Stage { placed, emotes, .. } = &mut *s;
    let mut moved = false;
    let rect = env.new_object("android/graphics/Rect", "()V", &[])?;
    for p in placed.values_mut() {
        let Some(Some(emote)) = emotes.get(&p.url) else { continue };
        let total = emote.frames.last().map_or(1, |f| f.1).max(1);
        let at = now.unsigned_abs() % total;
        let i = emote.frames.iter().position(|f| at < f.1).unwrap_or(0);
        if p.shown == Some(i) {
            continue;
        }
        if p.shown.is_none() {
            p.context.emit("load", json!({ "w": emote.size.0, "h": emote.size.1 }));
        } else if env.call_method(p.view.as_obj(), "getWindowVisibility", "()I", &[])?.i()? != 0
            || !env.call_method(p.view.as_obj(), "getGlobalVisibleRect", "(Landroid/graphics/Rect;)Z", &[JValue::Object(&rect)])?.z()? {
            continue;
        }
        p.shown = Some(i);
        moved = true;
        if let Some((bitmap, _)) = emote.frames.get(i) {
            env.call_method(p.view.as_obj(), "setImageBitmap", "(Landroid/graphics/Bitmap;)V", &[JValue::Object(bitmap.as_obj())])?;
        }
    }
    s.trim();
    if moved {
        s.changed = now;
    }
    s.resting = now - s.changed > 1000 && s.workers == 0;
    let wait = if s.resting { REST } else { STEP - now % STEP };
    drop(s);
    later(env, wait)
}

fn decode(bytes: &[u8]) -> image::ImageResult<Vec<image::Frame>> {
    if bytes.starts_with(b"GIF") {
        return image::codecs::gif::GifDecoder::new(Cursor::new(bytes))?.into_frames().collect_frames();
    }
    if bytes.starts_with(b"RIFF") {
        let d = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes))?;
        if d.has_animation() {
            return d.into_frames().collect_frames();
        }
    }
    Ok(vec![image::Frame::new(image::load_from_memory(bytes)?.into_rgba8())])
}

/// The file of `url`, from the disk when it was seen before.
fn fetch(url: &str) -> Result<Vec<u8>, String> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    let dir = DIR.get_or_init(|| {
        let dir = PathBuf::from(crate::android::folder("getCacheDir").ok()?).join(FOLDER);
        std::fs::create_dir_all(&dir).ok().map(|()| dir)
    });
    let name: String = url.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let file = dir.as_ref().map(|d| d.join(&name));
    if let Some(bytes) = file.as_ref().and_then(|f| std::fs::read(f).ok()) {
        return Ok(bytes);
    }
    let res = crate::twitch::bounded(ureq::get(url)).call().map_err(|e| e.to_string())?;
    let bytes = res.into_body().read_to_vec().map_err(|e| e.to_string())?;
    if let (Some(dir), Some(file)) = (dir, file) {
        let part = dir.join(format!(".{name}"));
        if let Err(e) = std::fs::write(&part, &bytes).and_then(|()| std::fs::rename(&part, file)) {
            log::warn!("emote not kept: {e}");
        }
    }
    Ok(bytes)
}

fn work() {
    loop {
        let url = {
            let mut s = stage();
            let Some(url) = s.wanted.pop_front() else {
                s.workers -= 1;
                return;
            };
            url
        };
        match load(&url) {
            Ok(e) => drop(stage().emotes.insert(url, Some(Arc::new(e)))),
            Err(e) => {
                log::warn!("emote {url}: {e}");
                // The next line with it tries again.
                stage().emotes.remove(&url);
            }
        }
    }
}

fn load(url: &str) -> Result<Emote, String> {
    let bytes = fetch(url)?;
    let frames = decode(&bytes).map_err(|e| e.to_string())?;
    let size = frames.first().map_or((1, 1), |f| f.buffer().dimensions());
    nsh::with_env(|env| {
        let config = env.get_static_field("android/graphics/Bitmap$Config", "ARGB_8888", "Landroid/graphics/Bitmap$Config;")?.l()?;
        let (mut end, mut out) = (0, Vec::new());
        for f in &frames {
            let (n, d) = f.delay().numer_denom_ms();
            // As the browsers: no time, or almost none, means a tenth of a second.
            let ms = u64::from(n / d.max(1));
            end += if ms <= 10 { 100 } else { ms };
            let px: Vec<i32> = f.buffer().pixels().map(|p| i32::from_be_bytes([p[3], p[0], p[1], p[2]])).collect();
            let len = i32::try_from(px.len()).unwrap_or(0);
            let (w, h) = (f.buffer().width().cast_signed(), f.buffer().height().cast_signed());
            let array = env.new_int_array(len)?;
            env.set_int_array_region(&array, 0, &px)?;
            let b = env
                .call_static_method("android/graphics/Bitmap", "createBitmap", "([IIILandroid/graphics/Bitmap$Config;)Landroid/graphics/Bitmap;", &[JValue::Object(&array), JValue::Int(w), JValue::Int(h), JValue::Object(&config)])?
                .l()?;
            out.push((env.new_global_ref(&b)?, end));
            env.delete_local_ref(b)?;
            env.delete_local_ref(array)?;
        }
        let bytes = frames.iter().map(|f| f.buffer().len()).sum();
        Ok(Emote { frames: out, size, bytes })
    })
    .map_err(|e| e.to_string())
}

struct EmoteView {
    id: u64,
    view: GlobalRef,
}

impl NativeComponent for EmoteView {
    fn view(&self) -> &GlobalRef {
        &self.view
    }

    fn set_prop(&mut self, env: &mut JNIEnv<'_>, name: &str, value: Option<&Value>) {
        let ("url", Some(url)) = (name, value.and_then(Value::as_str)) else { return };
        let mut s = stage();
        if let Some(p) = s.placed.get_mut(&self.id) {
            url.clone_into(&mut p.url);
            p.shown = None;
        }
        if !s.emotes.contains_key(url) {
            s.emotes.insert(url.to_owned(), None);
            s.wanted.push_back(url.to_owned());
            if s.workers < WORKERS {
                s.workers += 1;
                std::thread::spawn(work);
            }
        }
        drop(s);
        if let Err(e) = start_clock(env) {
            log::warn!("emotes' clock: {e}");
        }
    }

    fn destroy(&mut self, _: &mut JNIEnv<'_>) {
        stage().placed.remove(&self.id);
    }
}

pub fn register(components: &Components) {
    components.register(
        NAME,
        Rc::new(|context: ComponentContext| -> Box<dyn NativeComponent> {
            let view = context
                .with_env(|env| {
                    let v = env.new_object("android/widget/ImageView", "(Landroid/content/Context;)V", &[JValue::Object(context.android_context().as_obj())])?;
                    env.new_global_ref(v)
                })
                .expect("an ImageView");
            let mut s = stage();
            let id = s.next;
            s.next += 1;
            s.placed.insert(id, Placed { context, view: view.clone(), url: String::new(), shown: None });
            Box::new(EmoteView { id, view })
        }),
    );
}
