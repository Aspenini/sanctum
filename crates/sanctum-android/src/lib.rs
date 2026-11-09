//! Sanctum's Android shell: the APK's native library.
//!
//! Two processes load it. The app process runs the Slint UI from
//! [`android_main`]. Each HolyC program runs in a separate `:runner` process
//! started by the Kotlin `RunnerService`, which calls
//! [`Java_dev_sanctum_app_RunnerService_nativeRunSession`]. Stopping a program
//! kills that process, so programs never share runtime state with each other
//! or with the UI.
#![cfg(target_os = "android")]

mod jvm;
mod launcher;
mod picker;

use jni::JNIEnv;
use jni::objects::{JObject, JString};
use jni::sys::{JNI_FALSE, JNI_TRUE, jboolean};
use std::path::PathBuf;

#[unsafe(no_mangle)]
fn android_main(android_app: slint::android::AndroidApp) {
    if let Some(path) = android_app.internal_data_path() {
        sanctum_core::model::set_android_data_dir(path);
    }
    jvm::set_app(android_app.clone());
    slint::android::init(android_app).expect("failed to initialize the Android Slint backend");
    let platform = sanctum::platform::Platform {
        launcher: Box::new(launcher::ServiceLauncher),
        picker: Box::new(picker::AndroidPicker),
    };
    if let Err(error) = sanctum::app::run(platform) {
        eprintln!("{error}");
    }
}

/// Runs one program inside `RunnerService`'s process; returns when it ends.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_sanctum_app_RunnerService_nativeRunSession(
    mut env: JNIEnv,
    _service: JObject,
    entry: JString,
    address: JString,
    token: JString,
    templeos_root: JString,
    data_root: JString,
) -> jboolean {
    let mut text = |value: &JString| -> Option<String> {
        if value.is_null() {
            return None;
        }
        env.get_string(value)
            .ok()
            .map(|text| text.to_string_lossy().into_owned())
    };
    let (Some(entry), Some(address), Some(token)) = (text(&entry), text(&address), text(&token))
    else {
        return JNI_FALSE;
    };
    let config = sanctum_runner::SessionConfig {
        entry: PathBuf::from(entry),
        address,
        token,
        templeos_root: text(&templeos_root).map(PathBuf::from),
        data_root: text(&data_root)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from),
    };
    match sanctum_runner::run_session(config) {
        Ok(()) => JNI_TRUE,
        Err(error) => {
            eprintln!("{error}");
            JNI_FALSE
        }
    }
}
