//! Native Windows file dialogs; bounded snapshot/ODS reads.
use std::{ffi::OsString, io::{Read, Write}, os::windows::ffi::{OsStringExt, OsStrExt}, path::PathBuf};
use windows_sys::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, GetSaveFileNameW, GetOpenFileNameW, OPENFILENAMEW, OFN_EXPLORER, OFN_NOCHANGEDIR, OFN_FILEMUSTEXIST,
    OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST,
};

pub fn save(owner: isize, format: &str, content: &str) -> Result<Option<String>, String> {
    save_in(owner, format, content, None)
}

pub fn save_in(owner:isize, format:&str, content:&str, directory:Option<&str>) -> Result<Option<String>,String> {
    let Some(path)=choose_save(owner,format,directory)? else{return Ok(None)};
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().ok_or("Нужна папка назначения")?).map_err(|e|e.to_string())?;
    temp.write_all(content.as_bytes()).and_then(|_|temp.as_file().sync_all()).map_err(|e|e.to_string())?;
    temp.persist(&path).map_err(|e|e.to_string())?;
    Ok(Some(path.display().to_string()))
}
pub fn choose_save(owner:isize,format:&str,directory:Option<&str>)->Result<Option<PathBuf>,String>{
    let (filename, filter) = match format {
        "ods" => ("ONI_A650M_Profile.ods", "Профиль ONI (*.ods)\0*.ods\0\0"),
        "csv" => ("parameters.csv", "Параметры (*.csv)\0*.csv\0\0"),
        "snapshot" => ("ONI_A650M.odsnap.json", "Снимок ONI (*.odsnap.json)\0*.odsnap.json\0\0"),
        "comparison_csv" => ("comparison.csv", "Отчёт сравнения (*.csv)\0*.csv\0\0"),
        "recording" => ("ONI_A650M.odrec.jsonl", "Запись сеанса (*.odrec.jsonl)\0*.odrec.jsonl\0\0"),
        "recording_csv" => ("recording.csv", "Запись CSV (*.csv)\0*.csv\0\0"),
        _ => return Err("Неизвестный формат экспорта".into()),
    };
    let mut name = vec![0u16; 32768];
    for (to, from) in name.iter_mut().zip(filename.encode_utf16()) { *to = from; }
    let filter: Vec<u16> = filter.encode_utf16().collect();
    let extension = match format { "snapshot" => "odsnap.json", "recording"=>"odrec.jsonl", "comparison_csv"|"recording_csv" => "csv", _=>format };
    let ext: Vec<u16> = extension.encode_utf16().chain(Some(0)).collect();
    let initial = initial_dir(directory);
    // All string buffers live through the synchronous call on this worker.
    let mut dialog: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    dialog.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    dialog.hwndOwner = owner as _;
    dialog.lpstrFilter = filter.as_ptr();
    dialog.nFilterIndex = 1;
    dialog.lpstrFile = name.as_mut_ptr();
    dialog.nMaxFile = name.len() as u32;
    dialog.lpstrDefExt = ext.as_ptr();
    if let Some(ref initial)=initial { dialog.lpstrInitialDir=initial.as_ptr(); }
    dialog.Flags = OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    if unsafe { GetSaveFileNameW(&mut dialog) } == 0 {
        let error = unsafe { CommDlgExtendedError() };
        return if error == 0 { Ok(None) } else { Err(format!("Диалог сохранения: 0x{error:X}")) };
    }
    let length = name.iter().position(|&v| v == 0).ok_or("Некорректный путь")?;
    let path = PathBuf::from(OsString::from_wide(&name[..length]));
    if format=="snapshot" && !path.to_string_lossy().to_ascii_lowercase().ends_with(".odsnap.json") {
        // Do not silently redirect to a different path after overwrite confirmation.
        return Err("Выберите имя с расширением .odsnap.json".into());
    }
    if format=="comparison_csv" && !path.to_string_lossy().to_ascii_lowercase().ends_with(".csv") {return Err("Выберите имя с расширением .csv".into());}
    if format=="recording"&&!path.to_string_lossy().to_ascii_lowercase().ends_with(".odrec.jsonl"){return Err("Требуется .odrec.jsonl".into());}
    if format=="recording_csv"&&!path.to_string_lossy().to_ascii_lowercase().ends_with(".csv"){return Err("Требуется .csv".into());}
    Ok(Some(path))
}

fn initial_dir(directory:Option<&str>)->Option<Vec<u16>>{
    let dir=directory.filter(|d|!d.contains('\0')&&d.len()<32768)?;
    let path=std::path::Path::new(dir);
    if !path.is_absolute() || !path.is_dir(){return None;}
    Some(path.as_os_str().encode_wide().chain(Some(0)).collect())
}
#[derive(serde::Serialize)]
pub struct OpenedFile { pub path:String,pub content:String }
pub fn open(owner:isize,format:&str,directory:Option<&str>)->Result<Option<OpenedFile>,String>{
    let Some(path)=choose_open(owner,format,directory)? else{return Ok(None)};
    let mut bytes=Vec::new();
    std::fs::File::open(&path).map_err(|e|e.to_string())?.take(2*1024*1024+1).read_to_end(&mut bytes).map_err(|e|e.to_string())?;
    if bytes.len()>2*1024*1024{return Err("Файл превышает 2 МиБ".into());}
    let content=String::from_utf8(bytes).map_err(|e|e.to_string())?;
    Ok(Some(OpenedFile{path:path.display().to_string(),content}))
}
pub fn choose_open(owner:isize,format:&str,directory:Option<&str>)->Result<Option<PathBuf>,String>{
    let filter=match format {
        "snapshot"=>"Снимок ONI (*.odsnap.json)\0*.odsnap.json\0\0",
        "ods"=>"Профиль ONI (*.ods)\0*.ods\0\0",
        "recording"=>"Запись сеанса (*.odrec.jsonl)\0*.odrec.jsonl\0\0",
        _=>return Err("Неизвестный формат".into()),
    };
    let filter:Vec<u16>=filter.encode_utf16().collect();
    let initial=initial_dir(directory);
    let mut name=vec![0u16;32768];
    let mut dialog:OPENFILENAMEW=unsafe{std::mem::zeroed()};
    dialog.lStructSize=std::mem::size_of::<OPENFILENAMEW>() as u32;
    dialog.hwndOwner=owner as _;
    dialog.lpstrFilter=filter.as_ptr();dialog.nFilterIndex=1;
    dialog.lpstrFile=name.as_mut_ptr();dialog.nMaxFile=name.len() as u32;
    if let Some(ref initial)=initial{dialog.lpstrInitialDir=initial.as_ptr();}
    dialog.Flags=OFN_EXPLORER|OFN_FILEMUSTEXIST|OFN_PATHMUSTEXIST|OFN_NOCHANGEDIR;
    if unsafe{GetOpenFileNameW(&mut dialog)}==0{
        let error=unsafe{CommDlgExtendedError()};
        return if error==0{Ok(None)}else{Err(format!("Диалог открытия: 0x{error:X}"))};
    }
    let length=name.iter().position(|&v|v==0).ok_or("Некорректный путь")?;
    let path=PathBuf::from(OsString::from_wide(&name[..length]));
    let suffix=match format{"snapshot"=>".odsnap.json","recording"=>".odrec.jsonl",_=>".ods"};
    if !path.to_string_lossy().to_ascii_lowercase().ends_with(suffix){return Err("Неверное расширение файла".into());}
    Ok(Some(path))
}
