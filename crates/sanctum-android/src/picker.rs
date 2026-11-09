//! Android Storage Access Framework picker, via Kotlin `SlintActivity`.
//!
//! A NativeActivity subclass forwards `onActivityResult` into JNI. Kotlin
//! copies the picked tree or file into app storage so HolyC sees ordinary
//! filesystem paths.

use crate::jvm;
use jni::JNIEnv;
use jni::objects::{JObject, JString, JValue};
use jni::sys::jint;
use sanctum::platform::{PickKind, PickResult, Picker};
use std::cell::RefCell;
use std::path::PathBuf;

thread_local! {
    /// Where the pending pick's result goes. Only touched on the UI thread.
    static PENDING: RefCell<Option<PickResult>> = const { RefCell::new(None) };
}

pub struct AndroidPicker;

impl Picker for AndroidPicker {
    fn pick(&self, kind: PickKind, deliver: PickResult) {
        // A new request supersedes one the user abandoned.
        PENDING.with(|slot| *slot.borrow_mut() = Some(deliver));
        if let Err(error) = start_picker(kind) {
            eprintln!("unable to start Android picker: {error}");
            finish(None);
        }
    }
}

fn start_picker(kind: PickKind) -> Result<(), String> {
    jvm::with_activity(|env, activity| {
        match kind {
            PickKind::LibraryFolder | PickKind::TempleOsFolder => {
                env.call_method(activity, "pickFolder", "()V", &[])?;
            }
            PickKind::HolyCFile | PickKind::CoverImage => {
                let mime = env.new_string(if matches!(kind, PickKind::CoverImage) {
                    "image/*"
                } else {
                    "*/*"
                })?;
                env.call_method(
                    activity,
                    "pickFile",
                    "(Ljava/lang/String;)V",
                    &[JValue::Object(&mime)],
                )?;
            }
        }
        Ok(())
    })
}

/// Hand the result to the pending request on the UI thread.
fn finish(path: Option<PathBuf>) {
    if let Some(deliver) = PENDING.with(|slot| slot.borrow_mut().take()) {
        deliver(path);
    }
}

fn deliver(path: Option<PathBuf>) {
    let _ = slint::invoke_from_event_loop(move || finish(path));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_sanctum_app_SlintActivity_nativeOnPicked(
    mut env: JNIEnv,
    _activity: JObject,
    _request_code: jint,
    path: JString,
) {
    if path.is_null() {
        deliver(None);
        return;
    }
    match env.get_string(&path) {
        Ok(text) => {
            let text = text.to_string_lossy();
            deliver((!text.is_empty()).then(|| PathBuf::from(text.as_ref())));
        }
        Err(_) => deliver(None),
    }
}
