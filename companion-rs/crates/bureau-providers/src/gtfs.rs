//! The part of GTFS-realtime (https://gtfs.org/realtime/reference/) that bus departures need:
//! trip updates, down to the stop times. Written out by hand with `prost`'s derive instead of
//! generated from the `.proto` by a build script (no `protoc`, nothing run at build time); the
//! field numbers are the specification's. Every field the reader doesn't name is skipped by
//! `prost`, so a feed with vehicle positions, alerts or newer fields still reads.
//!
//! `trip_update.proto` fields (proto2, all optional here; a missing one is the default):
//! `FeedMessage { header = 1, entity = 2 }`, `FeedHeader { timestamp = 3 }`,
//! `FeedEntity { id = 1, trip_update = 3 }`, `TripUpdate { trip = 1, stop_time_update = 2 }`,
//! `TripDescriptor { route_id = 5 }`, `StopTimeUpdate { stop_id = 4, arrival = 2, departure = 3 }`,
//! `StopTimeEvent { time = 2 }`.

use prost::Message;
use prost::bytes::Buf;
use prost::encoding::{WireType, decode_key, decode_varint};

/// An entity (one trip's update) bigger than this is not a transit agency's: the feed is refused.
pub const MAX_ENTITY_BYTES: usize = 256 * 1024;
/// More entities than this in one feed and the feed is refused (the whole bus network of a big
/// city is a few thousand trips).
pub const MAX_ENTITIES: usize = 20_000;
/// More stop times than this at the wanted stops and the feed is refused: a trip passes a stop
/// once or twice, and few of the network's trips pass any one stop.
pub const MAX_KEPT: usize = 20_000;

#[derive(Clone, PartialEq, Message)]
pub struct FeedMessage {
    #[prost(message, optional, tag = "1")]
    pub header: Option<FeedHeader>,
    #[prost(message, repeated, tag = "2")]
    pub entity: Vec<FeedEntity>,
}

#[derive(Clone, PartialEq, Message)]
pub struct FeedHeader {
    /// When the feed was made, POSIX seconds; 0 or missing when the agency doesn't say.
    #[prost(uint64, optional, tag = "3")]
    pub timestamp: Option<u64>,
}

#[derive(Clone, PartialEq, Message)]
pub struct FeedEntity {
    #[prost(string, optional, tag = "1")]
    pub id: Option<String>,
    #[prost(message, optional, tag = "3")]
    pub trip_update: Option<TripUpdate>,
}

#[derive(Clone, PartialEq, Message)]
pub struct TripUpdate {
    #[prost(message, optional, tag = "1")]
    pub trip: Option<TripDescriptor>,
    #[prost(message, repeated, tag = "2")]
    pub stop_time_update: Vec<StopTimeUpdate>,
}

#[derive(Clone, PartialEq, Message)]
pub struct TripDescriptor {
    #[prost(string, optional, tag = "5")]
    pub route_id: Option<String>,
}

#[derive(Clone, PartialEq, Message)]
pub struct StopTimeUpdate {
    #[prost(message, optional, tag = "2")]
    pub arrival: Option<StopTimeEvent>,
    #[prost(message, optional, tag = "3")]
    pub departure: Option<StopTimeEvent>,
    #[prost(string, optional, tag = "4")]
    pub stop_id: Option<String>,
}

#[derive(Clone, PartialEq, Message)]
pub struct StopTimeEvent {
    /// POSIX seconds; 0 or missing when unknown.
    #[prost(int64, optional, tag = "2")]
    pub time: Option<i64>,
}

impl StopTimeUpdate {
    /// The departure time, else the arrival time (the last stop of a trip has only that); 0 when
    /// neither is given.
    pub fn when(&self) -> i64 {
        let time = |e: &Option<StopTimeEvent>| e.as_ref().and_then(|e| e.time).unwrap_or(0);
        match time(&self.departure) {
            0 => time(&self.arrival),
            t => t,
        }
    }
}

/// Why a feed was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedError {
    /// Not protobuf, or cut short.
    Malformed,
    /// An entity over `MAX_ENTITY_BYTES`.
    EntityTooBig,
    /// More than `MAX_ENTITIES` entities.
    TooManyEntities,
    /// More than `MAX_KEPT` stop times at the wanted stops.
    TooManyStopTimes,
}

impl std::fmt::Display for FeedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Malformed => "the reply is not a GTFS-realtime feed",
            Self::EntityTooBig => "the feed has an entity that is far too big",
            Self::TooManyEntities => "the feed has far too many entities",
            Self::TooManyStopTimes => "the feed has far too many times for one stop",
        })
    }
}

/// Reads a feed one entity at a time, so what is kept in memory is only what is wanted, not the
/// whole network's trips (`FeedMessage::decode` would build every entity, and a small body can
/// hold a very large number of them). The top-level fields are walked on the wire: `header` is
/// decoded, each `entity` is decoded alone (at most `MAX_ENTITY_BYTES`, at most `MAX_ENTITIES`
/// of them), reduced to the stop times for which `wanted(stop_id)` is true, and kept only if one
/// is left. Fields the reader doesn't name are skipped.
pub fn read_feed(bytes: &[u8], wanted: &dyn Fn(&str) -> bool) -> Result<FeedMessage, FeedError> {
    let mut buf = bytes;
    let mut feed = FeedMessage::default();
    let (mut seen, mut kept) = (0usize, 0usize);
    while buf.has_remaining() {
        let (tag, wire) = decode_key(&mut buf).map_err(|_| FeedError::Malformed)?;
        match (tag, wire) {
            (1 | 2, WireType::LengthDelimited) => {
                let len = decode_varint(&mut buf).map_err(|_| FeedError::Malformed)?;
                let len = usize::try_from(len).map_err(|_| FeedError::Malformed)?;
                if len > buf.remaining() {
                    return Err(FeedError::Malformed);
                }
                let (body, rest) = buf.split_at(len);
                buf = rest;
                if tag == 1 {
                    if len > MAX_ENTITY_BYTES {
                        return Err(FeedError::EntityTooBig);
                    }
                    feed.header = Some(FeedHeader::decode(body).map_err(|_| FeedError::Malformed)?);
                    continue;
                }
                seen += 1;
                if seen > MAX_ENTITIES {
                    return Err(FeedError::TooManyEntities);
                }
                if len > MAX_ENTITY_BYTES {
                    return Err(FeedError::EntityTooBig);
                }
                let mut entity = FeedEntity::decode(body).map_err(|_| FeedError::Malformed)?;
                if let Some(update) = entity.trip_update.as_mut() {
                    update
                        .stop_time_update
                        .retain(|s| s.stop_id.as_deref().is_some_and(wanted));
                    kept += update.stop_time_update.len();
                    if kept > MAX_KEPT {
                        return Err(FeedError::TooManyStopTimes);
                    }
                    // `retain` keeps the room of everything it dropped.
                    update.stop_time_update.shrink_to_fit();
                    if !update.stop_time_update.is_empty() {
                        feed.entity.push(entity);
                    }
                }
            }
            (_, WireType::Varint) => {
                decode_varint(&mut buf).map_err(|_| FeedError::Malformed)?;
            }
            (_, WireType::SixtyFourBit) => skip(&mut buf, 8)?,
            (_, WireType::ThirtyTwoBit) => skip(&mut buf, 4)?,
            (_, WireType::LengthDelimited) => {
                let len = decode_varint(&mut buf).map_err(|_| FeedError::Malformed)?;
                skip(
                    &mut buf,
                    usize::try_from(len).map_err(|_| FeedError::Malformed)?,
                )?;
            }
            // Groups are not in this schema.
            (_, WireType::StartGroup | WireType::EndGroup) => return Err(FeedError::Malformed),
        }
    }
    Ok(feed)
}

fn skip(buf: &mut &[u8], n: usize) -> Result<(), FeedError> {
    if n > buf.remaining() {
        return Err(FeedError::Malformed);
    }
    buf.advance(n);
    Ok(())
}
