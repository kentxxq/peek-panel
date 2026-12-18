use std::mem::size_of;

use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
};
use windows::core::{PCWSTR, w};

#[cfg(not(debug_assertions))]
const RUN_SUBKEY: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
#[cfg(not(debug_assertions))]
const RUN_VALUE: windows::core::PCWSTR = w!("PeekPanel");

/// 检测是否已开启 Windows 登录自启（DEV 构建固定禁用，不读写正式版注册表项）
pub fn is_autostart_enabled() -> bool {
    #[cfg(debug_assertions)]
    {
        false
    }
    #[cfg(not(debug_assertions))]
    {
        unsafe {
            let mut hkey = HKEY::default();
            if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, Some(0), KEY_READ, &mut hkey).is_err() {
                return false;
            }
            let mut size = 0_u32;
            let exists =
                RegQueryValueExW(hkey, RUN_VALUE, None, None, None, Some(&mut size)).is_ok()
                    && size > 0;
            let _ = RegCloseKey(hkey);
            exists
        }
    }
}

/// 开启或关闭 Windows 登录自启（DEV 构建为空操作，绝不读写 HKCU Run\PeekPanel）
pub fn set_autostart_enabled(_enabled: bool) -> Result<(), String> {
    #[cfg(debug_assertions)]
    {
        // DEV 构建不写入注册表
        Ok(())
    }
    #[cfg(not(debug_assertions))]
    {
        use std::mem::size_of;

        use windows::Win32::System::Registry::{KEY_WRITE, REG_SZ, RegDeleteValueW, RegSetValueExW};

        unsafe {
            let mut hkey = HKEY::default();
            if let Err(err) =
                RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, Some(0), KEY_WRITE, &mut hkey).ok()
            {
                return Err(format!("{err}"));
            }
            let result = if _enabled {
                match std::env::current_exe() {
                    Ok(exe) => {
                        let cmd = format!("\"{}\"", exe.display());
                        let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
                        let bytes = std::slice::from_raw_parts(
                            wide.as_ptr().cast::<u8>(),
                            wide.len() * size_of::<u16>(),
                        );
                        RegSetValueExW(hkey, RUN_VALUE, Some(0), REG_SZ, Some(bytes))
                            .ok()
                            .map_err(|err| format!("{err}"))
                    }
                    Err(err) => Err(format!("{err}")),
                }
            } else {
                RegDeleteValueW(hkey, RUN_VALUE)
                    .ok()
                    .map_err(|err| format!("{err}"))
            };
            let _ = RegCloseKey(hkey);
            result
        }
    }
}

/// 读取 Personalize 注册表键下的 DWORD 值
fn query_personalize_dword(value_name: PCWSTR) -> Option<u32> {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return None;
        }
        let mut val: u32 = 0;
        let mut val_type = REG_DWORD;
        let mut size = size_of::<u32>() as u32;
        let ok = RegQueryValueExW(
            hkey,
            value_name,
            None,
            Some(&mut val_type),
            Some((&mut val as *mut u32).cast::<u8>()),
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        ok.then_some(val)
    }
}

/// 检测 Windows 任务栏是否为浅色主题（SystemUsesLightTheme == 1）
pub fn is_taskbar_light_theme() -> bool {
    query_personalize_dword(w!("SystemUsesLightTheme")).is_some_and(|v| v != 0)
}

/// 检测 Windows 应用主题是否为浅色（优先读取 AppsUseLightTheme，失败回退 SystemUsesLightTheme）
pub fn is_system_light_theme() -> bool {
    query_personalize_dword(w!("AppsUseLightTheme"))
        .or_else(|| query_personalize_dword(w!("SystemUsesLightTheme")))
        .is_some_and(|v| v != 0)
}
