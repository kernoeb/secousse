//! What Android needs before the rest: where the app's files go, and the
//! system's store for the login.

use nsh::jni::JNIEnv;
use nsh::jni::objects::{JObject, JString, JValue};
use nsh::receiver::{self, Receiver};
use nsh_core::element::Lifecycle;
use nsh_core::prelude::*;
use tokio::sync::Notify;

/// `ActivityInfo`'s orientations, and `WindowInsetsController`'s way for the bars.
const SENSOR_LANDSCAPE: i32 = 6;
const UNSPECIFIED: i32 = -1;
const BY_SWIPE: i32 = 2;

/// What the downloaded pictures and the chat's emotes may take on the phone
/// when the app starts.
const PICTURES_MAX: u64 = 48 << 20;
const EMOTES_MAX: u64 = 16 << 20;

pub fn start() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        match folder("getFilesDir") {
            Ok(dir) => secousse_core::set_data_dir(dir.into()),
            Err(e) => log::error!("no folder for the app's files: {e}"),
        }
        secousse_core::auth::open_store();
        match folder("getCacheDir") {
            Ok(dir) => drop(std::thread::spawn(move || {
                let dir = std::path::Path::new(&dir);
                for (name, max) in [("nsh/com.kernoeb.secousse/images", PICTURES_MAX), (crate::emote_view::FOLDER, EMOTES_MAX)] {
                    if let Err(e) = secousse_core::pictures::trim(&dir.join(name), max)
                        && e.kind() != std::io::ErrorKind::NotFound
                    {
                        log::warn!("{name} not trimmed: {e}");
                    }
                }
            })),
            Err(e) => log::warn!("no folder for the pictures: {e}"),
        }
    });
}

/// The app's folder that `getter` of its `Context` gives.
pub fn folder(getter: &str) -> nsh::jni::errors::Result<String> {
    nsh::with_env(|env| {
        let app = env.call_static_method("android/app/ActivityThread", "currentApplication", "()Landroid/app/Application;", &[])?.l()?;
        let dir: JObject<'_> = env.call_method(&app, getter, "()Ljava/io/File;", &[])?.l()?;
        let path: JString<'_> = env.call_method(&dir, "getAbsolutePath", "()Ljava/lang/String;", &[])?.l()?.into();
        Ok(env.get_string(&path)?.into())
    })
}

/// Opened by its installer then from its icon, Android shows the app twice,
/// one over the other: the newer one goes, and the first one is back. True
/// when this is that newer one.
pub async fn close_if_second() -> bool {
    let asked = nsh_core::element::run_on_main_thread(|| {
        nsh::with_env(|env| {
            let Some(activity) = nsh::presenting_activity(env)? else { return Ok(false) };
            let second = !env.call_method(activity.as_obj(), "isTaskRoot", "()Z", &[])?.z()?;
            if second {
                log::info!("the app is open already: closing this second screen");
                env.call_method(activity.as_obj(), "finish", "()V", &[])?;
            }
            Ok(second)
        })
    });
    match asked.await {
        Ok(Ok(second)) => second,
        Ok(Err(e)) => {
            log::warn!("cannot tell whether the app is open already: {e}");
            false
        }
        Err(_) => false,
    }
}

/// Lays the screen on its side, or lets the phone decide, and hides the
/// system's bars while the video is alone.
pub fn turn(sideways: bool, alone: bool) {
    on_screen("turn the screen", move |env, activity| {
        let way = if sideways { SENSOR_LANDSCAPE } else { UNSPECIFIED };
        env.call_method(activity, "setRequestedOrientation", "(I)V", &[JValue::Int(way)])?;
        hide_bars(env, activity, alone)
    });
}

fn hide_bars(env: &mut JNIEnv<'_>, activity: &JObject<'_>, hide: bool) -> nsh::jni::errors::Result<()> {
    // Android 11 and later: before, the bars stay over the video.
    if sdk(env)? < 30 {
        return Ok(());
    }
    let window = env.call_method(activity, "getWindow", "()Landroid/view/Window;", &[])?.l()?;
    let bars = env.call_method(&window, "getInsetsController", "()Landroid/view/WindowInsetsController;", &[])?.l()?;
    if bars.is_null() {
        return Ok(());
    }
    env.call_method(&bars, "setSystemBarsBehavior", "(I)V", &[JValue::Int(BY_SWIPE)])?;
    let all = env.call_static_method("android/view/WindowInsets$Type", "systemBars", "()I", &[])?.i()?;
    env.call_method(&bars, if hide { "hide" } else { "show" }, "(I)V", &[JValue::Int(all)])?;
    Ok(())
}

/// Runs `f` with the app's screen, on its thread.
fn on_screen(what: &'static str, f: impl FnOnce(&mut JNIEnv<'_>, &JObject<'_>) -> nsh::jni::errors::Result<()> + Send + 'static) {
    drop(nsh_core::element::run_on_main_thread(move || {
        let done = nsh::with_env(|env| match nsh::presenting_activity(env)? {
            Some(activity) => f(env, activity.as_obj()),
            None => Ok(()),
        });
        if let Err(e) = done {
            log::warn!("cannot {what}: {e}");
        }
    }));
}

fn sdk(env: &mut JNIEnv<'_>) -> nsh::jni::errors::Result<i32> {
    env.get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?.i()
}

/// Opens `url` in the browser, over the app. Never in another app that takes
/// Twitch's links, as Xtra does: it would keep the login to itself.
pub fn browse(url: String) {
    on_screen("open the browser", move |env, activity| {
        const VIEW: &str = "android.intent.action.VIEW";
        let parse = |env: &mut JNIEnv<'_>, s: &str| -> nsh::jni::errors::Result<nsh::jni::objects::GlobalRef> {
            let s = env.new_string(s)?;
            let uri = env.call_static_method("android/net/Uri", "parse", "(Ljava/lang/String;)Landroid/net/Uri;", &[JValue::Object(&s)])?.l()?;
            env.new_global_ref(uri)
        };
        let view = env.new_string(VIEW)?;
        let make = |env: &mut JNIEnv<'_>, uri: &JObject<'_>| -> nsh::jni::errors::Result<nsh::jni::objects::GlobalRef> {
            let i = env.new_object("android/content/Intent", "(Ljava/lang/String;Landroid/net/Uri;)V", &[JValue::Object(&view), JValue::Object(uri)])?;
            env.new_global_ref(i)
        };
        let page = parse(env, &url)?;
        let intent = make(env, page.as_obj())?;
        // Only a browser takes a link to no site: it picks the app that opens.
        let any = parse(env, "http:")?;
        let browser = make(env, any.as_obj())?;
        let browsable = env.new_string("android.intent.category.BROWSABLE")?;
        env.call_method(browser.as_obj(), "addCategory", "(Ljava/lang/String;)Landroid/content/Intent;", &[JValue::Object(&browsable)])?;
        // By its name, and with the name in the link: else the browser gives
        // Twitch's next page, where it sends the login, to those apps.
        if let Some(name) = default_app(env, activity, browser.as_obj())? {
            let name = env.new_string(name)?;
            env.call_method(intent.as_obj(), "setPackage", "(Ljava/lang/String;)Landroid/content/Intent;", &[JValue::Object(&name)])?;
            let key = env.new_string("com.android.browser.application_id")?;
            env.call_method(intent.as_obj(), "putExtra", "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;", &[JValue::Object(&key), JValue::Object(&name)])?;
        } else {
            env.call_method(intent.as_obj(), "setSelector", "(Landroid/content/Intent;)V", &[JValue::Object(browser.as_obj())])?;
        }
        // Asks for a tab over the app (Custom Tabs), so that it stays awake
        // to hear the login; a browser without them opens as usual.
        let extras = env.new_object("android/os/Bundle", "()V", &[])?;
        let session = env.new_string("android.support.customtabs.extra.SESSION")?;
        env.call_method(&extras, "putBinder", "(Ljava/lang/String;Landroid/os/IBinder;)V", &[JValue::Object(&session), JValue::Object(&JObject::null())])?;
        env.call_method(intent.as_obj(), "putExtras", "(Landroid/os/Bundle;)Landroid/content/Intent;", &[JValue::Object(&extras)])?;
        env.call_method(activity, "startActivity", "(Landroid/content/Intent;)V", &[JValue::Object(intent.as_obj())])?;
        Ok(())
    });
}

/// The app that opens `intent`, if the user has chosen one.
fn default_app(env: &mut JNIEnv<'_>, activity: &JObject<'_>, intent: &JObject<'_>) -> nsh::jni::errors::Result<Option<String>> {
    const MATCH_DEFAULT_ONLY: i32 = 0x1_0000;
    let packages = env.call_method(activity, "getPackageManager", "()Landroid/content/pm/PackageManager;", &[])?.l()?;
    let found = env
        .call_method(&packages, "resolveActivity", "(Landroid/content/Intent;I)Landroid/content/pm/ResolveInfo;", &[JValue::Object(intent), JValue::Int(MATCH_DEFAULT_ONLY)])?
        .l()?;
    if found.is_null() {
        return Ok(None);
    }
    let info = env.get_field(&found, "activityInfo", "Landroid/content/pm/ActivityInfo;")?.l()?;
    let name: JString<'_> = env.get_field(&info, "packageName", "Ljava/lang/String;")?.l()?.into();
    let name: String = env.get_string(&name)?.into();
    // `android` is the list that asks which one to use.
    Ok((name != "android").then_some(name))
}

/// Closes the browser's tab over the app, once logged in, and waits for the
/// app to be in front: Android gives it no network behind the browser.
pub async fn come_back() {
    on_screen("come back from the browser", |env, activity| {
        const CLEAR_TOP: i32 = 0x0400_0000;
        const SINGLE_TOP: i32 = 0x2000_0000;
        let class = env.get_object_class(activity)?;
        let intent = env.new_object("android/content/Intent", "(Landroid/content/Context;Ljava/lang/Class;)V", &[JValue::Object(activity), JValue::Object(&class)])?;
        env.call_method(&intent, "addFlags", "(I)Landroid/content/Intent;", &[JValue::Int(CLEAR_TOP | SINGLE_TOP)])?;
        env.call_method(activity, "startActivity", "(Landroid/content/Intent;)V", &[JValue::Object(&intent)])?;
        Ok(())
    });
    loop {
        let _ = secousse_core::spawn(tokio::time::sleep(std::time::Duration::from_millis(300))).await;
        if untracked(lifecycle) == Lifecycle::Active {
            return;
        }
    }
}

/// Opens the system's installer on a downloaded update of this app.
pub fn install(apk: &std::path::Path) {
    /// May read the file, and in a task of its own: in ours, the updated app
    /// it opens would take itself for a second one and close.
    const FLAGS: i32 = 0x1000_0000 | 1;
    let Some(name) = apk.file_name().and_then(|n| n.to_str()).map(str::to_owned) else { return };
    on_screen("open the installer", move |env, activity| {
        let package: JString<'_> = env.call_method(activity, "getPackageName", "()Ljava/lang/String;", &[])?.l()?.into();
        let package: String = env.get_string(&package)?.into();
        let uri = env.new_string(format!("content://{package}.nsh-updater/{name}"))?;
        let uri = env.call_static_method("android/net/Uri", "parse", "(Ljava/lang/String;)Landroid/net/Uri;", &[JValue::Object(&uri)])?.l()?;
        let view = env.new_string("android.intent.action.VIEW")?;
        let intent = env.new_object("android/content/Intent", "(Ljava/lang/String;)V", &[JValue::Object(&view)])?;
        let kind = env.new_string("application/vnd.android.package-archive")?;
        env.call_method(&intent, "setDataAndType", "(Landroid/net/Uri;Ljava/lang/String;)Landroid/content/Intent;", &[JValue::Object(&uri), JValue::Object(&kind)])?;
        env.call_method(&intent, "addFlags", "(I)Landroid/content/Intent;", &[JValue::Int(FLAGS)])?;
        env.call_method(activity, "startActivity", "(Landroid/content/Intent;)V", &[JValue::Object(&intent)])?;
        Ok(())
    });
}

/// Whether leaving the app keeps the video over the others, in its small
/// window. `at`: where the video is now (left, top, right, bottom), in
/// points: the window grows from there. Android 12 and later.
pub fn float(on: bool, at: [f32; 4]) {
    on_screen("set the small window up (built without package-android.sh?)", move |env, activity| {
        if sdk(env)? < 31 {
            return Ok(());
        }
        let resources = env.call_method(activity, "getResources", "()Landroid/content/res/Resources;", &[])?.l()?;
        let metrics = env.call_method(&resources, "getDisplayMetrics", "()Landroid/util/DisplayMetrics;", &[])?.l()?;
        let density = env.get_field(&metrics, "density", "F")?.f()?;
        #[allow(clippy::cast_possible_truncation, reason = "a place on the screen")]
        let [l, t, r, b] = at.map(|v| JValue::Int((v * density).round() as i32));
        let rect = env.new_object("android/graphics/Rect", "(IIII)V", &[l, t, r, b])?;
        let shape = env.new_object("android/util/Rational", "(II)V", &[JValue::Int(16), JValue::Int(9)])?;
        const BUILDER: &str = "android/app/PictureInPictureParams$Builder";
        let builder = env.new_object(BUILDER, "()V", &[])?;
        env.call_method(&builder, "setAspectRatio", format!("(Landroid/util/Rational;)L{BUILDER};"), &[JValue::Object(&shape)])?;
        env.call_method(&builder, "setSourceRectHint", format!("(Landroid/graphics/Rect;)L{BUILDER};"), &[JValue::Object(&rect)])?;
        env.call_method(&builder, "setAutoEnterEnabled", format!("(Z)L{BUILDER};"), &[JValue::Bool(on.into())])?;
        let params = env.call_method(&builder, "build", "()Landroid/app/PictureInPictureParams;", &[])?.l()?;
        env.call_method(activity, "setPictureInPictureParams", "(Landroid/app/PictureInPictureParams;)V", &[JValue::Object(&params)])?;
        Ok(())
    });
}

/// The small window's button was pressed.
pub static PRESSED: Notify = Notify::const_new();

/// The pause or play button of the small window.
pub fn pause_button(playing: bool) {
    /// `android.R.drawable`'s icons, and `PendingIntent`'s flags: update the
    /// current one, immutable.
    const PAUSE: i32 = 0x0108_0023;
    const PLAY: i32 = 0x0108_0024;
    const FLAGS: i32 = 0x0800_0000 | 0x0400_0000;
    const ACTION: &str = "com.kernoeb.secousse.PAUSE";
    static HEARD: std::sync::OnceLock<Receiver> = std::sync::OnceLock::new();
    on_screen("set the small window's button", move |env, activity| {
        if sdk(env)? < 31 {
            return Ok(());
        }
        if HEARD.get().is_none() {
            let heard = receiver::register(env, ACTION, |_, _| {
                PRESSED.notify_one();
                Ok(())
            })?;
            let _ = HEARD.set(heard);
        }
        let action = env.new_string(ACTION)?;
        let intent = env.new_object("android/content/Intent", "(Ljava/lang/String;)V", &[JValue::Object(&action)])?;
        let package = env.call_method(activity, "getPackageName", "()Ljava/lang/String;", &[])?.l()?;
        env.call_method(&intent, "setPackage", "(Ljava/lang/String;)Landroid/content/Intent;", &[JValue::Object(&package)])?;
        let pending = env
            .call_static_method(
                "android/app/PendingIntent",
                "getBroadcast",
                "(Landroid/content/Context;ILandroid/content/Intent;I)Landroid/app/PendingIntent;",
                &[JValue::Object(activity), JValue::Int(0), JValue::Object(&intent), JValue::Int(FLAGS)],
            )?
            .l()?;
        let system = env.new_string("android")?;
        let icon = env
            .call_static_method(
                "android/graphics/drawable/Icon",
                "createWithResource",
                "(Ljava/lang/String;I)Landroid/graphics/drawable/Icon;",
                &[JValue::Object(&system), JValue::Int(if playing { PAUSE } else { PLAY })],
            )?
            .l()?;
        // Only screen readers use the name: they read these signs in the user's language.
        let name = env.new_string(if playing { "⏸" } else { "▶" })?;
        let button = env.new_object(
            "android/app/RemoteAction",
            "(Landroid/graphics/drawable/Icon;Ljava/lang/CharSequence;Ljava/lang/CharSequence;Landroid/app/PendingIntent;)V",
            &[JValue::Object(&icon), JValue::Object(&name), JValue::Object(&name), JValue::Object(&pending)],
        )?;
        let list = env.call_static_method("java/util/Collections", "singletonList", "(Ljava/lang/Object;)Ljava/util/List;", &[JValue::Object(&button)])?.l()?;
        // What is not set here stays as `float` set it.
        let builder = env.new_object("android/app/PictureInPictureParams$Builder", "()V", &[])?;
        env.call_method(&builder, "setActions", "(Ljava/util/List;)Landroid/app/PictureInPictureParams$Builder;", &[JValue::Object(&list)])?;
        let params = env.call_method(&builder, "build", "()Landroid/app/PictureInPictureParams;", &[])?.l()?;
        env.call_method(activity, "setPictureInPictureParams", "(Landroid/app/PictureInPictureParams;)V", &[JValue::Object(&params)])?;
        Ok(())
    });
}
