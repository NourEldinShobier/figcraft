use crate::NodeId;

#[test]
fn a_link_with_a_file_round_trips_and_old_links_still_parse() {
    let path = r"C:\My Designs\a&b.figcraft";
    let link = NodeId(12).link_in_file(path);
    assert!(link.starts_with("figcraft://node/12?file="), "{link}");
    assert!(!link.contains(' ') && !link.contains('\\') && !link.contains('&'), "{link}");
    assert_eq!(NodeId::parse_link(&link), Some((NodeId(12), Some(path.to_string()))));
    assert_eq!(link.parse::<NodeId>(), Ok(NodeId(12)), "agents' id parsing ignores the file");
    assert_eq!(NodeId::parse_link("figcraft://node/7"), Some((NodeId(7), None)));
    assert_eq!(NodeId::parse_link(" 0:7 "), Some((NodeId(7), None)));
    assert_eq!(NodeId::parse_link("hello"), None);
    assert_eq!(NodeId::parse_link("figcraft://node/7?file=%zz"), Some((NodeId(7), None)));
}
