//! `http/protobuf`: the OTLP JSON that talia builds, written as protobuf the
//! way effect's `otlpProtobuf.js` writes it, for the fields talia fills.

use serde_json::Value;

const VARINT: u64 = 0;
const I64: u64 = 1;
const LEN: u64 = 2;
const I32: u64 = 5;

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn varint(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.0.push((value & 0x7f) as u8 | 0x80);
            value >>= 7;
        }
        self.0.push(value as u8);
    }

    fn tag(&mut self, field: u64, kind: u64) {
        self.varint(field << 3 | kind);
    }

    fn number(&mut self, field: u64, value: u64) {
        self.tag(field, VARINT);
        self.varint(value);
    }

    fn fixed(&mut self, field: u64, value: u64) {
        self.tag(field, I64);
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn bytes(&mut self, field: u64, value: &[u8]) {
        self.tag(field, LEN);
        self.varint(value.len() as u64);
        self.0.extend_from_slice(value);
    }

    fn message(&mut self, field: u64, write: impl FnOnce(&mut Writer)) {
        let mut inner = Writer::default();
        write(&mut inner);
        self.bytes(field, &inner.0);
    }

    /// One field for each entry of the array `of[name]`.
    fn each(&mut self, field: u64, of: &Value, name: &str, write: fn(&mut Writer, &Value)) {
        for item in of[name].as_array().into_iter().flatten() {
            self.message(field, |inner| write(inner, item));
        }
    }

    fn string(&mut self, field: u64, value: &Value) {
        if let Some(text) = value.as_str().filter(|text| !text.is_empty()) {
            self.bytes(field, text.as_bytes());
        }
    }

    fn count(&mut self, field: u64, value: &Value) {
        if let Some(count) = value.as_u64().filter(|count| *count > 0) {
            self.number(field, count);
        }
    }

    /// A `fixed32`, if there is one.
    fn flags(&mut self, field: u64, value: &Value) {
        if let Some(flags) = value.as_u64() {
            self.tag(field, I32);
            self.0.extend_from_slice(&(flags as u32).to_le_bytes());
        }
    }

    /// The bytes of a hex id, if there is one.
    fn id(&mut self, field: u64, value: &Value) {
        let Some(hex) = value.as_str() else { return };
        let bytes: Vec<u8> = hex
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                let digit = |byte| char::from(byte).to_digit(16).unwrap_or(0) as u8;
                digit(pair[0]) << 4 | digit(pair[1])
            })
            .collect();
        self.bytes(field, &bytes);
    }
}

/// A 64-bit number, which OTLP JSON writes as a string where it must.
fn long(value: &Value) -> u64 {
    match value {
        Value::String(text) => text
            .parse::<u64>()
            .or_else(|_| text.parse::<i64>().map(|signed| signed as u64))
            .unwrap_or(0),
        _ => value
            .as_u64()
            .or_else(|| value.as_i64().map(|signed| signed as u64))
            .unwrap_or(0),
    }
}

fn any(w: &mut Writer, value: &Value) {
    if let Some(text) = value["stringValue"].as_str() {
        w.bytes(1, text.as_bytes());
    } else if let Some(flag) = value["boolValue"].as_bool() {
        w.number(2, u64::from(flag));
    } else if !value["intValue"].is_null() {
        w.number(3, long(&value["intValue"]));
    } else if let Some(number) = value["doubleValue"].as_f64() {
        w.fixed(4, number.to_bits());
    } else if value.get("arrayValue").is_some() {
        w.message(5, |w| w.each(1, &value["arrayValue"], "values", any));
    } else if value.get("kvlistValue").is_some() {
        w.message(6, |w| w.each(1, &value["kvlistValue"], "values", attribute));
    } else if let Some(bytes) = value["bytesValue"].as_str() {
        w.bytes(7, bytes.as_bytes());
    }
}

fn attribute(w: &mut Writer, value: &Value) {
    let key = value["key"].as_str().unwrap_or_default();
    w.bytes(1, key.as_bytes());
    w.message(2, |w| any(w, &value["value"]));
}

fn resource(w: &mut Writer, value: &Value) {
    w.each(1, value, "attributes", attribute);
    w.count(2, &value["droppedAttributesCount"]);
}

fn scope(w: &mut Writer, value: &Value) {
    let name = value["name"].as_str().unwrap_or_default();
    w.bytes(1, name.as_bytes());
    w.string(2, &value["version"]);
    w.each(3, value, "attributes", attribute);
    w.count(4, &value["droppedAttributesCount"]);
}

fn event(w: &mut Writer, value: &Value) {
    w.fixed(1, long(&value["timeUnixNano"]));
    let name = value["name"].as_str().unwrap_or_default();
    w.bytes(2, name.as_bytes());
    w.each(3, value, "attributes", attribute);
    w.count(4, &value["droppedAttributesCount"]);
}

fn status(w: &mut Writer, value: &Value) {
    w.string(2, &value["message"]);
    w.number(3, long(&value["code"]));
}

fn span(w: &mut Writer, value: &Value) {
    w.id(1, &value["traceId"]);
    w.id(2, &value["spanId"]);
    w.string(3, &value["traceState"]);
    w.id(4, &value["parentSpanId"]);
    let name = value["name"].as_str().unwrap_or_default();
    w.bytes(5, name.as_bytes());
    w.number(6, long(&value["kind"]));
    w.fixed(7, long(&value["startTimeUnixNano"]));
    w.fixed(8, long(&value["endTimeUnixNano"]));
    w.each(9, value, "attributes", attribute);
    w.count(10, &value["droppedAttributesCount"]);
    w.each(11, value, "events", event);
    w.count(12, &value["droppedEventsCount"]);
    w.each(13, value, "links", link);
    w.count(14, &value["droppedLinksCount"]);
    w.message(15, |w| status(w, &value["status"]));
    w.flags(16, &value["flags"]);
}

fn link(w: &mut Writer, value: &Value) {
    w.id(1, &value["traceId"]);
    w.id(2, &value["spanId"]);
    w.string(3, &value["traceState"]);
    w.each(4, value, "attributes", attribute);
    w.count(5, &value["droppedAttributesCount"]);
    w.flags(6, &value["flags"]);
}

fn log_record(w: &mut Writer, value: &Value) {
    w.fixed(1, long(&value["timeUnixNano"]));
    w.number(2, long(&value["severityNumber"]));
    w.string(3, &value["severityText"]);
    w.message(5, |w| any(w, &value["body"]));
    w.each(6, value, "attributes", attribute);
    w.count(7, &value["droppedAttributesCount"]);
    w.id(9, &value["traceId"]);
    w.id(10, &value["spanId"]);
    w.fixed(11, long(&value["observedTimeUnixNano"]));
}

fn number_point(w: &mut Writer, value: &Value) {
    w.fixed(2, long(&value["startTimeUnixNano"]));
    w.fixed(3, long(&value["timeUnixNano"]));
    if let Some(number) = value["asDouble"].as_f64() {
        w.fixed(4, number.to_bits());
    }
    if !value["asInt"].is_null() {
        w.fixed(6, long(&value["asInt"]));
    }
    w.each(7, value, "attributes", attribute);
}

fn histogram_point(w: &mut Writer, value: &Value) {
    let double = |value: &Value| value.as_f64().unwrap_or(0.0).to_bits();
    w.fixed(2, long(&value["startTimeUnixNano"]));
    w.fixed(3, long(&value["timeUnixNano"]));
    w.fixed(4, long(&value["count"]));
    w.fixed(5, double(&value["sum"]));
    for count in value["bucketCounts"].as_array().into_iter().flatten() {
        w.fixed(6, long(count));
    }
    for bound in value["explicitBounds"].as_array().into_iter().flatten() {
        w.fixed(7, double(bound));
    }
    w.each(9, value, "attributes", attribute);
    w.fixed(11, double(&value["min"]));
    w.fixed(12, double(&value["max"]));
}

fn metric(w: &mut Writer, value: &Value) {
    let name = value["name"].as_str().unwrap_or_default();
    w.bytes(1, name.as_bytes());
    w.string(2, &value["description"]);
    w.string(3, &value["unit"]);
    if value.get("gauge").is_some() {
        w.message(5, |w| {
            w.each(1, &value["gauge"], "dataPoints", number_point)
        });
    }
    if let Some(sum) = value.get("sum") {
        w.message(7, |w| {
            w.each(1, sum, "dataPoints", number_point);
            w.number(2, long(&sum["aggregationTemporality"]));
            w.number(3, u64::from(sum["isMonotonic"] == true));
        });
    }
    if let Some(histogram) = value.get("histogram") {
        w.message(9, |w| {
            w.each(1, histogram, "dataPoints", histogram_point);
            w.number(2, long(&histogram["aggregationTemporality"]));
        });
    }
}

/// A `TracesData`, `LogsData` or `MetricsData`.
pub(crate) fn encode(data: &Value) -> Vec<u8> {
    let mut w = Writer::default();
    w.each(1, data, "resourceSpans", |w, item| {
        w.message(1, |w| resource(w, &item["resource"]));
        w.each(2, item, "scopeSpans", |w, item| {
            w.message(1, |w| scope(w, &item["scope"]));
            w.each(2, item, "spans", span);
            w.string(3, &item["schemaUrl"]);
        });
        w.string(3, &item["schemaUrl"]);
    });
    w.each(1, data, "resourceLogs", |w, item| {
        w.message(1, |w| resource(w, &item["resource"]));
        w.each(2, item, "scopeLogs", |w, item| {
            w.message(1, |w| scope(w, &item["scope"]));
            w.each(2, item, "logRecords", log_record);
        });
    });
    w.each(1, data, "resourceMetrics", |w, item| {
        w.message(1, |w| resource(w, &item["resource"]));
        w.each(2, item, "scopeMetrics", |w, item| {
            w.message(1, |w| scope(w, &item["scope"]));
            w.each(2, item, "metrics", metric);
        });
    });
    w.0
}
