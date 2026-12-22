//! Names this installation's Windows audio sessions "Kass" with its icon in the volume mixer; volume is never changed.
use std::collections::HashSet;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use windows::core::{Interface, HSTRING};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::{
    eRender, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};

/// Kass.exe and everything it started (the WebView2 processes play the audio).
fn owned() -> HashSet<u32> {
    let mut parents = Vec::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return HashSet::new() };
        let mut row = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut row).is_ok();
        while more {
            parents.push((row.th32ProcessID, row.th32ParentProcessID));
            more = Process32NextW(snapshot, &mut row).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    let mut set = HashSet::from([std::process::id()]);
    loop {
        let before = set.len();
        for (pid, parent) in &parents {
            if set.contains(parent) {
                set.insert(*pid);
            }
        }
        if set.len() == before {
            return set;
        }
    }
}

fn apply(icon: &HSTRING) -> windows::core::Result<()> {
    let owned = owned();
    let name = HSTRING::from("Kass");
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for i in 0..devices.GetCount()? {
            // A disconnected output is retried on the next pass.
            let Ok(device) = devices.Item(i) else { continue };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let Ok(sessions) = manager.GetSessionEnumerator() else { continue };
            for j in 0..sessions.GetCount().unwrap_or(0) {
                let Ok(control) = sessions.GetSession(j) else { continue };
                let Ok(control2) = control.cast::<IAudioSessionControl2>() else { continue };
                if !control2.GetProcessId().is_ok_and(|pid| owned.contains(&pid)) {
                    continue;
                }
                let read = |value: windows::core::Result<windows::core::PWSTR>| -> String {
                    value.map(|p| { let s = p.to_string().unwrap_or_default(); CoTaskMemFree(Some(p.0 as *const _)); s }).unwrap_or_default()
                };
                if read(control.GetIconPath()) != icon.to_string() {
                    let _ = control.SetIconPath(icon, std::ptr::null());
                }
                if read(control.GetDisplayName()) != "Kass" {
                    let _ = control.SetDisplayName(&name, std::ptr::null());
                }
            }
        }
    }
    Ok(())
}

pub fn start(icon: PathBuf) {
    if !icon.is_file() {
        return;
    }
    let _ = thread::Builder::new().name("kass-audio-branding".into()).spawn(move || {
        let icon = HSTRING::from(icon.as_os_str());
        unsafe {
            if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                return;
            }
        }
        loop {
            let _ = apply(&icon);
            thread::sleep(Duration::from_secs(3));
        }
    });
}
