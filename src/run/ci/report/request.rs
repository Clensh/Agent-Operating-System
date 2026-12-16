//! Protect runs split into batches against a runner silently selecting a
//! different number of tests. Compare before crediting a successful result.
use super::{Breakdown, Format};
use crate::run::ci::manifest::provided;
use serde::{Deserialize, Serialize, de::Error};
use std::num::NonZeroU32;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
enum Request {
    Summary(#[serde(deserialize_with = "name")] Format),
    Pinned {
        #[serde(deserialize_with = "name")]
        format: Format,
        expected: NonZeroU32,
        #[serde(
            default,
            deserialize_with = "provided",
            skip_serializing_if = "Option::is_none"
        )]
        files: Option<NonZeroU32>,
        #[serde(
            default,
            deserialize_with = "provided",
            skip_serializing_if = "Option::is_none"
        )]
        listed: Option<NonZeroU32>,
    },
}

// Serde's enum representation also accepts {"vitest":null}. Require a
// string so a malformed object cannot silently drop the count check.
fn name<'de, D: serde::Deserializer<'de>>(data: D) -> Result<Format, D::Error> {
    use serde::de::IntoDeserializer;
    Format::deserialize(String::deserialize(data)?.into_deserializer())
}

#[derive(Clone, Copy, Serialize)]
pub(in crate::run::ci) struct Reporter(Request);

impl<'de> Deserialize<'de> for Reporter {
    fn deserialize<D: serde::Deserializer<'de>>(data: D) -> Result<Self, D::Error> {
        let request = Request::deserialize(data)?;
        if let Request::Pinned {
            format,
            expected,
            files,
            listed,
        } = request
        {
            if (files.is_some() || listed.is_some()) && !matches!(format, Format::Vitest) {
                return Err(D::Error::custom("files and listed require a Vitest report"));
            }
            if listed.is_some_and(|n| n < expected) {
                return Err(D::Error::custom("listed cannot be smaller than expected"));
            }
        }
        Ok(Self(request))
    }
}

impl Reporter {
    pub(super) fn format(self) -> Format {
        match self.0 {
            Request::Summary(format) | Request::Pinned { format, .. } => format,
        }
    }

    pub(in crate::run::ci) fn is_vitest(self) -> bool {
        matches!(self.format(), Format::Vitest)
    }

    pub(super) fn discrepancy(self, count: u64, stats: Option<&Breakdown>) -> Option<String> {
        let Request::Pinned {
            expected,
            files,
            listed,
            ..
        } = self.0
        else {
            return None;
        };
        if u64::from(expected.get()) != count {
            return Some(format!(
                "Test count mismatch. Reported {count}, expected {expected}"
            ));
        }
        if let Some(stats) = stats {
            for (field, got, want) in [
                ("files", stats.files.total, files),
                ("tests listed", stats.tests.total, listed),
            ] {
                if let Some(n) = want
                    && n.get() != got
                {
                    return Some(format!(
                        "Vitest {field} mismatch. Reported {got}, expected {n}"
                    ));
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn old_and_pinned_reports_round_trip_unchanged() {
        for name in ["libtest", "pytest", "tap", "unittest", "vitest"] {
            for value in [json!(name), json!({"format":name,"expected":2})] {
                let report: Reporter = serde_json::from_value(value.clone()).unwrap();
                assert_eq!(report.is_vitest(), name == "vitest");
                assert_eq!(serde_json::to_value(report).unwrap(), value);
            }
        }
    }

    #[test]
    fn malformed_counts_never_turn_into_an_unpinned_report() {
        for value in [
            json!({"expected":2}),
            json!({"format":"tap"}),
            json!({"format":"tap","expected":2,"files":1}),
            json!({"format":"unittest","expected":2,"listed":2}),
            json!({"format":"vitest","expected":2,"listed":1}),
            json!({"format":"vitest","expected":2,"files":null}),
            json!({"format":"vitest","expected":2,"files":0}),
            json!({"format":"vitest","expected":2,"skipped":1}),
            json!({"format":"pytest","expected":0}),
            json!({"format":"pytest","expected":-1}),
            json!({"format":"pytest","expected":1u64<<32}),
            json!({"format":"pytest","expected":"2"}),
            json!({"format":"unknown","expected":1}),
            json!({"vitest":null}),
            json!({"format":{"vitest":null},"expected":3}),
        ] {
            assert!(
                serde_json::from_value::<Reporter>(value.clone()).is_err(),
                "{value}"
            );
        }
    }
}
