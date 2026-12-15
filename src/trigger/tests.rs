use mxlink::matrix_sdk::ruma::{OwnedRoomAliasId, OwnedRoomId};

use super::parse_request;

#[test]
fn parses_room_id_and_prompt() {
    let request = parse_request("!ops:example.com\nDisk is full.\nMore detail.\n").unwrap();

    assert_eq!(
        OwnedRoomId::try_from(request.target).unwrap().as_str(),
        "!ops:example.com"
    );
    assert_eq!(request.prompt, "Disk is full.\nMore detail.");
}

#[test]
fn parses_a_room_alias() {
    let request = parse_request("#ops:example.com\nDisk is full.\n").unwrap();

    assert_eq!(
        OwnedRoomAliasId::try_from(request.target).unwrap().as_str(),
        "#ops:example.com"
    );
    assert_eq!(request.prompt, "Disk is full.");
}

#[test]
fn rejects_neither_a_room_id_nor_a_room_alias() {
    assert!(parse_request("@trinity:eecc.de\nDisk is full.\n").is_err());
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
