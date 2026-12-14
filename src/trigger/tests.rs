use super::parse_request;

#[test]
fn parses_room_id_and_prompt() {
    let request = parse_request("!ops:example.com\nDisk is full.\nMore detail.\n").unwrap();

    assert_eq!(request.room_id.as_str(), "!ops:example.com");
    assert_eq!(request.prompt, "Disk is full.\nMore detail.");
}

#[test]
fn rejects_a_room_alias() {
    assert!(parse_request("#ops:example.com\nDisk is full.\n").is_err());
}

#[test]
fn rejects_a_room_id_without_a_prompt() {
    assert!(parse_request("!ops:example.com").is_err());
    assert!(parse_request("!ops:example.com\n  \n").is_err());
}

#[test]
fn rejects_an_empty_file() {
    assert!(parse_request(" \n").is_err());
}
