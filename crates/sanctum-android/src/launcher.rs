//! Starts runners in `RunnerService`'s separate `:runner` process.

use crate::jvm;
use jni::objects::JValue;
use sanctum_core::client::{LaunchRequest, RunnerLauncher, RunnerProcess};
use std::io;

pub struct ServiceLauncher;

impl RunnerLauncher for ServiceLauncher {
    fn launch(&self, request: &LaunchRequest<'_>) -> io::Result<Box<dyn RunnerProcess>> {
        jvm::with_activity(|env, activity| {
            let entry = env.new_string(request.entry.to_string_lossy())?;
            let address = env.new_string(request.address.to_string())?;
            let token = env.new_string(request.token)?;
            let root = match request.templeos_root {
                Some(root) => env.new_string(root.to_string_lossy())?.into(),
                None => jni::objects::JObject::null(),
            };
            let data = env.new_string(request.data_root.to_string_lossy())?;
            env.call_method(
                activity,
                "startRunner",
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
                &[
                    JValue::Object(&entry),
                    JValue::Object(&address),
                    JValue::Object(&token),
                    JValue::Object(&root),
                    JValue::Object(&data),
                ],
            )?;
            Ok(())
        })
        .map_err(io::Error::other)?;
        Ok(Box::new(ServiceProcess))
    }
}

/// The runner process. Its end is observed through the closed connection.
struct ServiceProcess;

impl RunnerProcess for ServiceProcess {
    fn has_exited(&mut self) -> io::Result<bool> {
        Ok(false)
    }

    fn kill(&mut self) {
        if let Err(error) = jvm::with_activity(|env, activity| {
            env.call_method(activity, "stopRunner", "()V", &[])?;
            Ok(())
        }) {
            eprintln!("unable to stop the runner process: {error}");
        }
    }
}
