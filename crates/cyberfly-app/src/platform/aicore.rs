use anyhow::{Result, ensure};
use jni::{
    JavaVM,
    objects::{JClass, JObject, JString, JValue},
};

pub(super) fn request(prompt: Option<String>) -> Result<String> {
    let context = ndk_context::android_context();
    // Waft registered a process-lifetime VM and global application context.
    let vm = unsafe { JavaVM::from_raw(context.vm().cast())? };
    let application = unsafe { JObject::from_raw(context.context().cast()) };
    let mut env = vm.attach_current_thread()?;
    let result = env.with_local_frame(16, |env| -> Result<String> {
        let loader = env
            .call_method(
                &application,
                "getClassLoader",
                "()Ljava/lang/ClassLoader;",
                &[],
            )?
            .l()?;
        let name = env.new_string("io.cyberfly.node.SharedChat")?;
        let class = env
            .call_method(
                loader,
                "loadClass",
                "(Ljava/lang/String;)Ljava/lang/Class;",
                &[JValue::Object(&name)],
            )?
            .l()?;
        let input = match prompt {
            Some(text) => JObject::from(env.new_string(text)?),
            None => JObject::null(),
        };
        let reply = env
            .call_static_method(
                JClass::from(class),
                "request",
                "(Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&input)],
            )?
            .l()?;
        let value: String = env.get_string(&JString::from(reply))?.into();
        ensure!(!value.trim().is_empty(), "AICore unavailable");
        Ok(value)
    });
    if env.exception_check()? {
        env.exception_clear()?;
    }
    result
}
