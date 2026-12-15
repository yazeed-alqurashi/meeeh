//! Native Windows file dialogs.

use std::path::PathBuf;
use windows::core::{PCWSTR, Result};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;

fn filters(spec: &[(&str, &str)]) -> (Vec<Vec<u16>>, Vec<COMDLG_FILTERSPEC>) {
    let mut store = Vec::new();
    for (n, p) in spec {
        store.push(crate::util::wide(n));
        store.push(crate::util::wide(p));
    }
    let specs = (0..spec.len()).map(|i| COMDLG_FILTERSPEC { pszName: PCWSTR(store[2 * i].as_ptr()), pszSpec: PCWSTR(store[2 * i + 1].as_ptr()) }).collect();
    (store, specs)
}

fn result_path(item: &IShellItem) -> Result<PathBuf> {
    unsafe {
        let p = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as _));
        Ok(PathBuf::from(s))
    }
}

pub fn open_file(owner: HWND, title: &str, spec: &[(&str, &str)]) -> Option<PathBuf> {
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let (_keep, specs) = filters(spec);
        let _ = dlg.SetFileTypes(&specs);
        let t = crate::util::wide(title);
        let _ = dlg.SetTitle(PCWSTR(t.as_ptr()));
        let _ = dlg.SetOptions(dlg.GetOptions().ok()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST);
        dlg.Show(Some(owner)).ok()?;
        result_path(&dlg.GetResult().ok()?).ok()
    }
}

pub fn save_file(owner: HWND, title: &str, default_name: &str, ext: &str, spec: &[(&str, &str)]) -> Option<PathBuf> {
    unsafe {
        let dlg: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let (_keep, specs) = filters(spec);
        let _ = dlg.SetFileTypes(&specs);
        let t = crate::util::wide(title);
        let _ = dlg.SetTitle(PCWSTR(t.as_ptr()));
        let n = crate::util::wide(default_name);
        let _ = dlg.SetFileName(PCWSTR(n.as_ptr()));
        let e = crate::util::wide(ext);
        let _ = dlg.SetDefaultExtension(PCWSTR(e.as_ptr()));
        let _ = dlg.SetOptions(dlg.GetOptions().ok()? | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT);
        dlg.Show(Some(owner)).ok()?;
        result_path(&dlg.GetResult().ok()?).ok()
    }
}
