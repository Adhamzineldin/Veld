use super::*;
use crate::testutil::ir;

const SHOP: &str = r#"
model Room { id: uuid, capacity: int @min(1), closed: bool }
/// What a guest sends. The rest is ours.
model NewBooking {
  guests: int @min(1)
  start: date
  end: date
  note?: string @length(max: 200)
  rule order: end > start message "The stay must end after it starts"
}
enum Status {
  pending, paid,
  flow pending -> paid
  final paid
}
model Booking extends NewBooking { id: uuid @readonly, status: Status = .pending }
model User { id: uuid, suspended: bool }
principal User
error RoomFull 409 { capacity: int }
policy MayBook(user: User) {
  permit when true
  forbid when user.suspended message "Suspended"
}
@auth(bearer)
service Bookings at "/bookings" {
  /// Anyone may look.
  @auth(none)
  get "/rooms" listRooms(@query limit?: int) -> Room[]
  post "/{roomId}" createBooking(roomId: uuid, body: NewBooking) -> 201 Booking | RoomFull {
    fact room: Room = roomId
    allow MayBook(user)
    require not room.closed
    require body.guests <= room.capacity else RoomFull { capacity: room.capacity }
    ensure starts: result.status == .pending
  }
}
example "one guest fits" {
  given room = { capacity: 2, closed: false }
  createBooking(body: { guests: 1 }) -> ok
}
"#;

#[test]
fn the_text_is_the_contract_in_its_own_words_and_smaller() {
    let text = context(&ir(SHOP), &|_| true).text();
    for line in [
        "service Bookings at \"/bookings\" auth bearer (principal user: User)",
        "  GET \"/bookings/rooms\" listRooms(@query limit?: int) -> 200 Room[] @auth(none)  // Anyone may look.",
        "  POST \"/bookings/{roomId}\" createBooking(roomId: uuid, body: NewBooking) -> 201 Booking | 403 Forbidden | 404 NotFound | 409 RoomFull",
        "    fact room: Room = roomId",
        "    allow MayBook(user)",
        "    require body.guests <= room.capacity else RoomFull",
        "    ensure starts: result.status == .pending",
        "    examples: \"one guest fits\"",
        "  forbid when user.suspended message \"Suspended\"",
        "  rule order: end > start message \"The stay must end after it starts\"",
        "enum Status { pending, paid }",
        "  flow pending -> paid",
        "error RoomFull 409 { capacity: int }",
        "model Booking extends NewBooking { id: uuid @readonly, status: Status = .pending }",
    ] {
        assert!(
            text.lines().any(|l| l == line),
            "no line `{line}` in:\n{text}"
        );
    }
    assert!(text.contains("  // What a guest sends."), "{text}");
    assert!(!text.contains("The rest is ours"), "{text}");
}

#[test]
fn packages_are_chosen_by_name_and_the_prelude_is_never_listed() {
    let ir = ir(SHOP);
    assert!(context(&ir, &|_| false).packages.is_empty());
    let all = context(&ir, &|_| true);
    assert_eq!(all.packages.len(), 1);
    assert_eq!(all.packages[0].services[0].endpoints.len(), 2);
}

#[test]
fn two_runs_give_the_same_bytes() {
    let ir = ir(SHOP);
    let once = serde_json::to_string(&context(&ir, &|_| true)).unwrap();
    assert_eq!(
        once,
        serde_json::to_string(&context(&ir, &|_| true)).unwrap()
    );
}
