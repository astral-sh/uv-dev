use serde::{Serialize, Serializer};
use uv_distribution_types::{Requirement, RequirementReport};

#[derive(Serialize)]
struct RequirementsReport {
    requirement: Option<RequirementReport>,
    with: Vec<RequirementReport>,
}

pub(super) fn serialize<S: Serializer>(
    requirements: &[Requirement],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let mut requirements = requirements.iter().map(RequirementReport::from);
    RequirementsReport {
        requirement: requirements.next(),
        with: requirements.collect(),
    }
    .serialize(serializer)
}
