use std::io::{Cursor, Read};

pub(super) const EXPANDED_LIMIT: u64 = 64 * 1024 * 1024;

pub(super) fn validate(extension: &str, bytes: &[u8], limit: u64) -> Result<u64, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    if archive.len() > 4096 {
        return Err("Office package has too many parts".into());
    }
    let mut remaining = limit;
    let mut types = String::new();
    for i in 0..archive.len() {
        let member = archive.by_index(i).map_err(|e| e.to_string())?;
        if member.enclosed_name().is_none() || member.size() > remaining {
            return Err("invalid Office part path or expanded size".into());
        }
        let name = member.name().map_err(|e| e.to_string())?;
        if name.to_ascii_lowercase().ends_with("vbaproject.bin") {
            return Err("macro-enabled Office files are unsupported".into());
        }
        let expected = member.size();
        let is_types = name == "[Content_Types].xml";
        let mut reader = member.take(expected + 1);
        let count = if is_types {
            if expected > 1024 * 1024 || !types.is_empty() {
                return Err("invalid Office content types part".into());
            }
            reader
                .read_to_string(&mut types)
                .map_err(|e| e.to_string())? as u64
        } else {
            std::io::copy(&mut reader, &mut std::io::sink()).map_err(|e| e.to_string())?
        };
        if count != expected {
            return Err("Office part length mismatch".into());
        }
        remaining -= count;
    }
    let (family, shape) = match extension {
        "docx" => ("wordprocessingml", "document"),
        "dotx" => ("wordprocessingml", "template"),
        "xlsx" => ("spreadsheetml", "sheet"),
        "xltx" => ("spreadsheetml", "template"),
        "pptx" => ("presentationml", "presentation"),
        "potx" => ("presentationml", "template"),
        _ => return Err("unsupported Office format".into()),
    };
    let expected =
        format!("application/vnd.openxmlformats-officedocument.{family}.{shape}.main+xml");
    let xml = roxmltree::Document::parse(&types).map_err(|e| e.to_string())?;
    let ns = "http://schemas.openxmlformats.org/package/2006/content-types";
    if !xml.root_element().has_tag_name((ns, "Types")) {
        return Err("invalid Office content type manifest".into());
    }
    let mut matched = false;
    for part in xml
        .root_element()
        .children()
        .filter(|node| node.is_element())
    {
        let mime = part.attribute("ContentType").unwrap_or_default();
        if mime.to_ascii_lowercase().contains("macroenabled")
            || mime.to_ascii_lowercase().contains("vbaproject")
        {
            return Err("macro-enabled Office files are unsupported".into());
        }
        if part.has_tag_name((ns, "Override"))
            && mime == expected
            && let Some(path) = part
                .attribute("PartName")
                .and_then(|name| name.strip_prefix('/'))
            && archive.by_name(path).is_ok()
        {
            matched = true;
        }
    }
    if matched {
        Ok(limit - remaining)
    } else {
        Err("Office package type does not match its extension".into())
    }
}
