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
