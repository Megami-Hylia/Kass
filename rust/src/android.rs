//! JNI entry point for the Android app (it.kass.app.Native.start).
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;

use jni::objects::{JClass, JObjectArray, JString};
use jni::sys::jstring;
use jni::JNIEnv;

fn text(env: &mut JNIEnv, value: &JString) -> String {
    env.get_string(value).map(|s| s.into()).unwrap_or_default()
}

fn list(env: &mut JNIEnv, array: &JObjectArray) -> Vec<String> {
    let n = env.get_array_length(array).unwrap_or(0);
    (0..n).filter_map(|i| { let o = env.get_object_array_element(array, i).ok()?; Some(text(env, &JString::from(o))) }).collect()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_it_kass_app_Native_start<'l>(
    mut env: JNIEnv<'l>, _class: JClass<'l>, local: JString<'l>, www: JString<'l>, ffmpeg: JString<'l>, ffprobe: JString<'l>,
    ytdlp: JObjectArray<'l>, extra: JObjectArray<'l>,
) -> jstring {
    let (local, www, ffmpeg, ffprobe) = (text(&mut env, &local), text(&mut env, &www), text(&mut env, &ffmpeg), text(&mut env, &ffprobe));
    let (ytdlp, extra) = (list(&mut env, &ytdlp), list(&mut env, &extra));
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let mut cfg = crate::Config::new(PathBuf::from(local), PathBuf::from(www));
        cfg.ffmpeg = ffmpeg;
        cfg.ffprobe = ffprobe;
        cfg.ytdlp = ytdlp;
        cfg.env = extra.iter().filter_map(|pair| pair.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect();
        crate::start(cfg)
    }));
    let message = match outcome {
        Ok(Ok(())) => return std::ptr::null_mut(),
        Ok(Err((3, _))) => "La porta 8765 del telefono è già usata da un'altra app.".to_string(),
        Ok(Err((_, detail))) => format!("La libreria di Kass non si apre: {detail}"),
        Err(_) => "Errore interno all'avvio di Kass.".to_string(),
    };
    env.new_string(message).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}
