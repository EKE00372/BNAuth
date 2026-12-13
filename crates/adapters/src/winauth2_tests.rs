use super::*;
use crate::common::{CODES, sample};
use bnauth_core::{MAX_ENTRY_CHARS, VaultSnapshot};

fn record() -> Authenticator {
    sample(
        &VaultSnapshot::new_empty(),
        0,
        " 繁體 & <title> \"' 😀 ",
        "備註\r\n第二行\t<&>\"' -- ]]> ",
        CODES,
    )
    .record()
}

#[test]
fn exports_original_secretdata_and_separate_escaped_metadata_without_deriving_restore_code() {
    let mut record = record();
    record.alias = "不匯出的別名-A".into();
    let xml = encode(&record, Some(-1234)).unwrap();
    assert!(!xml.contains(&record.alias));
    assert!(!xml.contains("alias"));
    assert!(!xml.contains("group"));
    let packed = format!(
        "3132333435363738393031323334353637383930{}",
        b"US-1234-5678-9012"
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect::<String>()
    );
    assert!(xml.contains(&format!("<secretdata encrypted=\"\">{packed}</secretdata>")));
    assert!(xml.contains("<servertimediff>-1234</servertimediff>"));
    assert!(xml.contains(&format!("xmlns:bnauth=\"{METADATA_NAMESPACE}\"")));
    assert!(
        xml.contains("<bnauth:title> 繁體 &amp; &lt;title&gt; &quot;&apos; 😀 </bnauth:title>")
    );
    assert!(xml.contains(
        "<bnauth:note>備註&#13;&#10;第二行&#9;&lt;&amp;&gt;&quot;&apos; -- ]]&gt; </bnauth:note>"
    ));
    assert!(xml.contains("<bnauth:serial>US-1234-5678-9012</bnauth:serial>"));
    assert!(xml.contains("<bnauth:restoreCode>AbCd123456</bnauth:restoreCode>"));
    assert!(!xml.contains("restorecodeverified"));
    assert_eq!(xml.matches("<authenticator ").count(), 1);
}

#[test]
fn local_clock_compatibility_preserves_missing_fields_and_measured_offsets() {
    let mut record = record();
    record.serial = None;
    record.restore_code = None;
    let original = record.clone();
    for (offset, expected) in [
        (None, 1),
        (Some(0), 1),
        (Some(1234), 1234),
        (Some(-1234), -1234),
    ] {
        let xml = encode(&record, offset).unwrap();
        assert!(xml.contains(
            "<secretdata encrypted=\"\">3132333435363738393031323334353637383930</secretdata>"
        ));
        assert!(xml.contains("<bnauth:serial></bnauth:serial>"));
        assert!(xml.contains("<bnauth:restoreCode></bnauth:restoreCode>"));
        assert!(xml.contains(&format!("<servertimediff>{expected}</servertimediff>")));
        assert_eq!(xml.matches("<servertimediff>").count(), 1);
        assert!(xml.contains("<autorefresh>true</autorefresh>"));
        assert_eq!(record, original, "the compatibility offset is XML-only");
    }
}

#[test]
fn preserves_whitespace_and_maximum_stored_note_instead_of_display_truncation() {
    let mut record = record();
    record.name = "  原始標題\r\n  ".into();
    let text = "長".repeat(MAX_ENTRY_CHARS - 7);
    record.description = format!("  {text} \r\n\t ");
    assert_eq!(record.description.chars().count(), MAX_ENTRY_CHARS);
    let xml = encode(&record, None).unwrap();
    assert!(xml.contains("<bnauth:title>  原始標題&#13;&#10;  </bnauth:title>"));
    assert!(xml.contains(&format!(
        "<bnauth:note>  {text} &#13;&#10;&#9; </bnauth:note>"
    )));
}

#[test]
fn rejects_unrepresentable_xml_instead_of_dropping_information() {
    let mut record = record();
    record.description = "有效 JSON 備註中的控制字元\u{1}".into();
    assert!(encode(&record, None).unwrap_err().contains("U+0001"));
    record.description = "\u{fffe}".into();
    assert!(encode(&record, None).unwrap_err().contains("U+FFFE"));
}

#[test]
fn filename_defaults_to_title_and_stays_safe_on_windows() {
    let mut record = record();
    record.name = "主帳號".into();
    assert_eq!(suggested_filename(&record), "主帳號.xml");
    record.serial = None;
    record.id = uuid::Uuid::new_v4();
    assert_eq!(suggested_filename(&record), "主帳號.xml");
    record.name = "CON.foo/<>:\"\\|?*\r\n".into();
    let filename = suggested_filename(&record);
    assert!(filename.starts_with("_CON.foo"));
    assert!(filename.ends_with(".xml"));
    assert!(!filename.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*', '\r', '\n']));
    record.name = "😀".repeat(MAX_ENTRY_CHARS);
    assert!(suggested_filename(&record).encode_utf16().count() < 160);
}
