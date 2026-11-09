//! Access to the Java side of `SlintActivity` from Rust.

use jni::objects::JObject;
use jni::sys::jobject;
use jni::{JNIEnv, JavaVM};
use std::sync::{Mutex, PoisonError};

static ANDROID_APP: Mutex<Option<slint::android::AndroidApp>> = Mutex::new(None);

pub fn set_app(app: slint::android::AndroidApp) {
    *ANDROID_APP.lock().unwrap_or_else(PoisonError::into_inner) = Some(app);
}

/// Run `f` with a JNI environment attached to this thread and the activity.
pub fn with_activity<R>(
    f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<R>,
) -> Result<R, String> {
    let app = ANDROID_APP
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .ok_or_else(|| "Android app not initialized".to_string())?;
    let vm =
        unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }.map_err(|error| error.to_string())?;
    let mut env = vm
        .attach_current_thread()
        .map_err(|error| error.to_string())?;
    // `activity_as_ptr` is owned by Android. `JObject` is only used as a
    // borrowed JNI handle for the duration of these calls.
    let activity = unsafe { JObject::from_raw(app.activity_as_ptr() as jobject) };
    f(&mut env, &activity).map_err(|error| error.to_string())
}
