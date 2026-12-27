mod abi;
mod backend;
mod bridge;
mod model;

use abi::*;
use backend::{HostApi, Operation, Output};
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;
use yanxu_native_sdk::{ModuleBuilder, OwnedResource, SdkValue, validate_raw_host};

static MODULE: OnceLock<usize> = OnceLock::new();
static ERROR_MESSAGE: &[u8] = b"yanxu-gui rejected the operation";
static PANIC_CODE: &[u8] = b"GUI_BACKEND_PANIC";
static PANIC_MESSAGE: &[u8] = b"panic isolated inside yanxu-gui backend";

static FUNCTIONS: &[(&str, Operation)] = &[
    ("应用创建", Operation::CreateApplication),
    ("窗口创建", Operation::CreateWindow),
    ("布局创建", Operation::CreateLayout),
    ("控件创建", Operation::CreateControl),
    ("属性设置", Operation::SetProperty),
    ("属性获取", Operation::GetProperty),
    ("事件绑定", Operation::BindEvent),
    ("显示", Operation::Show),
    ("隐藏", Operation::Hide),
    ("关闭", Operation::Close),
    ("运行", Operation::Run),
    ("退出", Operation::Exit),
    ("定时器创建", Operation::CreateTimer),
    ("主题设置", Operation::SetTheme),
    ("剪贴板读取", Operation::ClipboardRead),
    ("剪贴板写入", Operation::ClipboardWrite),
    ("文件对话框", Operation::Dialog),
    ("画布命令", Operation::CanvasCommand),
    ("自定义事件", Operation::EmitCustom),
    ("调试快照", Operation::DebugSnapshot),
];

static RESOURCE_TYPES: &[&str] = &[
    "yanxu.gui.application",
    "yanxu.gui.window",
    "yanxu.gui.layout",
    "yanxu.gui.control",
    "yanxu.gui.timer",
];

#[unsafe(no_mangle)]
pub extern "C" fn yanxu_native_module_v2() -> *const NativeModule {
    *MODULE.get_or_init(|| {
        let mut builder = ModuleBuilder::new("yanxu-gui").capabilities(0b111_1111);
        for &(name, operation) in FUNCTIONS {
            builder =
                builder.function_with_context(name, (operation as usize) as *mut c_void, dispatch);
        }
        for &resource_type in RESOURCE_TYPES {
            builder = builder.resource_type(resource_type);
        }
        builder.build_leaked() as usize
    }) as *const NativeModule
}

unsafe extern "C" fn dispatch(
    context: *mut c_void,
    arguments: *const Value,
    count: usize,
    host: *const NativeHost,
    output: *mut Value,
    error: *mut NativeError,
) -> i32 {
    if output.is_null() {
        return fail(error, "GUI_HOST_ABI");
    }
    let host = match unsafe { read_host(host) } {
        Ok(host) => host,
        Err(code) => return fail(error, code),
    };
    let Some(operation) = Operation::from_context(context) else {
        return fail(error, "GUI_FUNCTION");
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        let arguments = unsafe { bridge::decode_arguments(arguments, count) }?;
        unsafe { backend::call(operation, &arguments, host) }
    }));
    match result {
        Ok(Ok(Output::Value(value))) => {
            unsafe { *output = bridge::encode_data(value) };
            OK
        }
        Ok(Ok(Output::Resource(resource))) => {
            let owned =
                OwnedResource::from_boxed(resource.type_name, resource.parent, resource.resource);
            unsafe { *output = SdkValue::Resource(owned).into_raw() };
            OK
        }
        Ok(Err(code)) => fail(error, code),
        Err(_) => {
            if let Some(error) = unsafe { error.as_mut() } {
                *error = NativeError {
                    code: PANIC_CODE.as_ptr(),
                    code_length: PANIC_CODE.len(),
                    message: PANIC_MESSAGE.as_ptr(),
                    message_length: PANIC_MESSAGE.len(),
                };
            }
            ERROR
        }
    }
}

unsafe fn read_host(host: *const NativeHost) -> Result<HostApi, &'static str> {
    let host = unsafe { validate_raw_host(host) }.map_err(|_| "GUI_HOST_ABI")?;
    Ok(HostApi(host))
}

fn fail(error: *mut NativeError, code: &'static str) -> i32 {
    if let Some(error) = unsafe { error.as_mut() } {
        *error = NativeError {
            code: code.as_ptr(),
            code_length: code.len(),
            message: ERROR_MESSAGE.as_ptr(),
            message_length: ERROR_MESSAGE.len(),
        };
    }
    ERROR
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;

    #[test]
    fn host_table_is_not_read_past_an_undersized_prefix() {
        let prefix = NativeHostPrefix {
            abi_version: ABI,
            struct_size: std::mem::size_of::<NativeHostPrefix>(),
        };
        let host = (&raw const prefix).cast::<NativeHost>();

        assert!(matches!(unsafe { read_host(host) }, Err("GUI_HOST_ABI")));
    }

    #[test]
    fn complete_matching_host_table_is_accepted() {
        let host = NativeHost {
            abi_version: ABI,
            struct_size: std::mem::size_of::<NativeHost>(),
            context: ptr::null_mut(),
            callback_retain: None,
            callback_release: None,
            callback_post: None,
            wake: None,
            pump: None,
            has_permission: None,
            resource_get: None,
            event_loop_id: 1,
            owner_thread_token: 1,
        };

        assert!(unsafe { read_host(&raw const host) }.is_ok());
    }
}
