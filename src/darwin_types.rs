use compact_str::CompactString;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(rename = "Pport")]
pub struct Pport {
    #[serde(rename = "uR")]
    pub update_record: Option<UpdateRecord>,
    #[serde(rename = "sR")]
    pub schedule_record: Option<UpdateRecord>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateRecord {
    #[serde(rename = "@updateOrigin")]
    pub update_origin: Option<CompactString>,
    #[serde(rename = "schedule", default)]
    pub schedules: Vec<Schedule>,
    #[serde(rename = "deactivated", default)]
    pub deactivated: Vec<DeactivatedSchedule>,
    #[serde(rename = "TS", default)]
    pub train_status: Vec<TrainStatus>,
    #[serde(rename = "TO", default)]
    pub train_order: Vec<TrainOrder>,
    #[serde(rename = "OW", default)]
    pub station_message: Vec<StationMessage>,
    #[serde(rename = "loading", default)]
    pub loading: Vec<Loading>, // Note: Check if capital 'L' or lowercase. Usually strict XML is sensitive.
    // Based on user request/Darwin schema, Loading might be new v16 topic but typically LO?
    // User message said "Loading LO". I will add alias.
    #[serde(alias = "LO", default)]
    pub loading_alias: Vec<Loading>,

    #[serde(rename = "association", default)]
    pub association: Vec<Association>,
    #[serde(rename = "scheduleFormations", default)]
    pub schedule_formations: Vec<crate::formations::v2::ScheduleFormations>,
    #[serde(rename = "trainAlert", default)]
    pub train_alert: Vec<TrainAlert>,
    #[serde(rename = "trackingId", default)]
    pub tracking_id: Vec<TrackingId>,
    #[serde(rename = "alarm", default)]
    pub rtti_alarm: Vec<RTTIAlarm>,
}

#[derive(Debug, Deserialize)]
pub struct Formation {
    #[serde(rename = "@rid")]
    pub rid: CompactString,
    #[serde(rename = "coach", default)] // Assuming 'coach' is the element name
    pub coaches: Vec<Coach>,
}

#[derive(Debug, Deserialize)]
pub struct Coach {
    #[serde(rename = "@number")]
    pub number: CompactString,
    #[serde(rename = "@coachClass")]
    pub class: Option<CompactString>,
}

#[derive(Debug, Deserialize)]
pub struct DeactivatedSchedule {
    #[serde(rename = "@rid")]
    pub rid: CompactString,
}

#[derive(Debug, Deserialize)]
pub struct Schedule {
    #[serde(rename = "@rid")]
    pub rid: CompactString,
    #[serde(rename = "@uid")]
    pub uid: CompactString,
    #[serde(rename = "@ssd")]
    pub ssd: CompactString,
    #[serde(rename = "@deleted", default)]
    pub deleted: bool,
    #[serde(rename = "@isActive")]
    pub is_active: Option<bool>,
    #[serde(rename = "$value", default)]
    pub locations: Vec<ScheduleElement>,
}

#[derive(Debug, Deserialize)]
pub enum ScheduleElement {
    #[serde(rename = "OR")]
    Origin(ScheduleLocation),
    #[serde(rename = "IP")]
    Intermediate(ScheduleLocation),
    #[serde(rename = "DT")]
    Destination(ScheduleLocation),
    #[serde(rename = "OPOR")]
    OperationalOrigin(ScheduleLocation),
    #[serde(rename = "OPIP")]
    OperationalIntermediate(ScheduleLocation),
    #[serde(rename = "OPDT")]
    OperationalDestination(ScheduleLocation),
    #[serde(rename = "PP")]
    Passing(ScheduleLocation),
    #[serde(rename = "cancelReason")]
    CancelReason(LateReason),
}

#[derive(Debug, Deserialize)]
pub struct ScheduleLocation {
    #[serde(rename = "@can", default)]
    pub canceled: bool,
}

impl Schedule {
    /// A cancellation reason can also describe a part-cancellation. Only mark
    /// the whole trip canceled when all its passenger calling points say can=true.
    pub fn whole_trip_canceled(&self) -> bool {
        let mut calls = self.locations.iter().filter_map(|loc| match loc {
            ScheduleElement::Origin(loc) | ScheduleElement::Intermediate(loc)
            | ScheduleElement::Destination(loc) => Some(loc.canceled),
            _ => None,
        }).peekable();
        calls.peek().is_some() && calls.all(|canceled| canceled)
    }
}

#[derive(Debug, Deserialize)]
pub struct TrainStatus {
    #[serde(rename = "@rid")]
    pub rid: CompactString,
    #[serde(rename = "@uid")]
    pub uid: CompactString,
    #[serde(rename = "@ssd")]
    pub ssd: CompactString,
    #[serde(rename = "@isActive")]
    pub is_active: Option<bool>,
    #[serde(rename = "LateReason")]
    pub late_reason: Option<LateReason>,
    #[serde(rename = "Location", default)]
    pub locations: Vec<Location>,
}

#[derive(Debug, Deserialize)]
pub struct LateReason {
    #[serde(rename = "$value")]
    pub value: Option<CompactString>, // Reason Text
}

#[derive(Debug, Deserialize)]
pub struct Location {
    #[serde(rename = "@tpl")]
    pub tiploc: Option<CompactString>,
    #[serde(rename = "@wta")]
    pub wta: Option<CompactString>,
    #[serde(rename = "@wtp")]
    pub wtp: Option<CompactString>,
    #[serde(rename = "@wtd")]
    pub wtd: Option<CompactString>,
    #[serde(rename = "@ptd")]
    pub ptd: Option<CompactString>,
    #[serde(rename = "plat")]
    pub platform: Option<Platform>,
    #[serde(rename = "suppr")]
    pub suppr: Option<bool>, // Add suppr flag
    #[serde(rename = "arr")]
    pub arr: Option<Forecast>,
    #[serde(rename = "dep")]
    pub dep: Option<Forecast>,
    #[serde(rename = "pass")]
    pub pass: Option<Forecast>,
    #[serde(rename = "length")]
    pub length: Option<CompactString>,
}

#[derive(Debug, Deserialize)]
pub struct Platform {
    #[serde(rename = "$value")]
    pub number: Option<CompactString>,
    #[serde(rename = "@cisPlatsup")]
    pub cis_suppressed: Option<bool>,
    #[serde(rename = "@platsup")]
    pub platsup: Option<bool>, // Suppressed from public view
    #[serde(rename = "@conf")]
    pub conf: Option<bool>, // Confirmed
    #[serde(rename = "@platsrc")]
    pub platsrc: Option<CompactString>, // Source (A = Automatic, M = Manual)
    #[serde(rename = "cisPlatsup")]
    pub cis_platsup_elem: Option<bool>, // Sometimes element? (Schema says attr, but user note had element example?) No, user example had attr.
                                        // User example: <fc:plat platsup="true" cisPlatsup="true">2</fc:plat> -> attributes.
}

#[derive(Debug, Deserialize)]
pub struct Forecast {
    #[serde(rename = "@et")]
    pub et: Option<CompactString>,
    #[serde(rename = "@at")]
    pub at: Option<CompactString>,
}

// New Types

#[derive(Debug, Deserialize)]
pub struct TrainOrder {
    #[serde(rename = "@tiploc")]
    pub tiploc: CompactString,
    #[serde(rename = "@crs")]
    pub crs: CompactString,
    #[serde(rename = "@platform")]
    pub platform: Option<CompactString>,
    #[serde(rename = "set")]
    pub set: Option<TrainOrderSet>,
    #[serde(rename = "clear")]
    pub clear: Option<TrainOrderClear>,
}

#[derive(Debug, Deserialize)]
pub struct TrainOrderSet {
    #[serde(rename = "first")]
    pub first: Option<TrainOrderItem>,
    #[serde(rename = "second")]
    pub second: Option<TrainOrderItem>,
    #[serde(rename = "third")]
    pub third: Option<TrainOrderItem>,
}

#[derive(Debug, Deserialize)]
pub struct TrainOrderClear {
    // Empty element usually
}

#[derive(Debug, Deserialize)]
pub struct TrainOrderItem {
    #[serde(rename = "rid")]
    pub rid: Option<TrainOrderRid>,
    #[serde(rename = "trainID")]
    pub train_id: Option<CompactString>,
}

#[derive(Debug, Deserialize)]
pub struct TrainOrderRid {
    #[serde(rename = "$value")]
    pub value: CompactString, // The RID
    #[serde(rename = "@wta")]
    pub wta: Option<CompactString>,
    #[serde(rename = "@wtd")]
    pub wtd: Option<CompactString>,
    #[serde(rename = "@pta")]
    pub pta: Option<CompactString>,
    #[serde(rename = "@ptd")]
    pub ptd: Option<CompactString>,
}

#[derive(Debug, Deserialize)]
pub struct StationMessage {
    #[serde(rename = "@id")]
    pub id: CompactString,
    #[serde(rename = "@cat")]
    pub category: CompactString,
    #[serde(rename = "Msg")]
    pub message: CompactString, // Msg is an element
    #[serde(rename = "Station")]
    pub stations: Option<Vec<StationMessageStation>>,
}

#[derive(Debug, Deserialize)]
pub struct StationMessageStation {
    #[serde(rename = "@crs")]
    pub crs: CompactString,
}

#[derive(Debug, Deserialize)]
pub struct Loading {
    #[serde(rename = "@rid")]
    pub rid: CompactString,
    // Add loading fields as needed
}

// Completed Structs
#[derive(Debug, Deserialize)]
pub struct Association {
    #[serde(rename = "@tiploc")]
    pub tiploc: CompactString,
    #[serde(rename = "@category")]
    pub category: CompactString, // JJ=Join, VV=Divide, NP=NextWorking, etc.
    #[serde(rename = "main")]
    pub main: AssociationService,
    #[serde(rename = "assoc")]
    pub assoc: AssociationService,
}

#[derive(Debug, Deserialize)]
pub struct AssociationService {
    #[serde(rename = "@rid")]
    pub rid: CompactString,
    #[serde(rename = "@pta")]
    pub pta: Option<CompactString>,
    #[serde(rename = "@ptd")]
    pub ptd: Option<CompactString>,
    #[serde(rename = "@wta")]
    pub wta: Option<CompactString>,
    #[serde(rename = "@wtd")]
    pub wtd: Option<CompactString>,
}

#[derive(Debug, Deserialize)]
pub struct TrainAlert {
    #[serde(rename = "@id")]
    pub id: CompactString,
    // Alert logic is complex, often involves referencing other alerts or messages.
    // Placeholder for now sufficient until specific alert logic requested?
    // User requested "Fill in the other placeholder types".
    // Basic structure:
    #[serde(rename = "AlertWithdrawn")]
    pub withdrawn: Option<CompactString>, // Element
    #[serde(rename = "AlertService")]
    pub service: Option<Vec<AlertService>>,
}

#[derive(Debug, Deserialize)]
pub struct AlertService {
    #[serde(rename = "@rid")]
    pub rid: CompactString,
    #[serde(rename = "Location")]
    pub location: Option<Vec<CompactString>>, // Tpl
}

#[derive(Debug, Deserialize)]
pub struct TrackingId {
    #[serde(rename = "@id")]
    pub id: CompactString,
    #[serde(rename = "@correct")]
    pub correct: bool, // "true" or "false"
}

#[derive(Debug, Deserialize)]
pub struct RTTIAlarm {
    #[serde(rename = "@id")]
    pub id: CompactString,
    #[serde(rename = "set")]
    pub set: Option<RTTIAlarmSet>,
    #[serde(rename = "clear")]
    pub clear: Option<CompactString>, // Element value is ID usually? Or empty? Wiki says "clear element and the same unique identifier".
}

#[derive(Debug, Deserialize)]
pub struct RTTIAlarmSet {
    #[serde(rename = "@tdAreaFail")]
    pub td_area_fail: Option<bool>,
    #[serde(rename = "@tyrell")]
    pub tyrell: Option<bool>,
    // and others
}

#[cfg(test)]
mod tests {
    use super::*;
    use quick_xml::de::from_str;

    #[test]
    fn test_reproduce_ts_error() {
        // 1. Simplest - Empty TS
        let xml_empty = r#"<Pport ts="T" version="16.0"><uR updateOrigin="TD"><TS rid="1" uid="U" ssd="D"></TS></uR></Pport>"#;
        let res: Result<Pport, _> = from_str(xml_empty);
        assert!(res.is_ok(), "Failed empty TS: {:?}", res.err());

        // 2. TS with Location (Simple)
        let xml_loc = r#"<Pport ts="T" version="16.0"><uR updateOrigin="TD"><TS rid="1" uid="U" ssd="D"><Location tpl="L1"></Location></TS></uR></Pport>"#;
        let res: Result<Pport, _> = from_str(xml_loc);
        assert!(res.is_ok(), "Failed simple Location: {:?}", res.err());

        // 3. TS with Location (With children)
        let xml_full = r#"<Pport ts="T" version="16.0"><uR updateOrigin="TD"><TS rid="1" uid="U" ssd="D"><Location tpl="L1"><length>4</length></Location></TS></uR></Pport>"#;
        let res: Result<Pport, _> = from_str(xml_full);
        match res {
            Ok(_) => println!("Successfully parsed Full Pport"),
            Err(e) => panic!("Failed full parsing: {:?}", e),
        }
    }
}
