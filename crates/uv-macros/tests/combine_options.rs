use uv_macros::CombineOptions;

trait Combine {
    fn combine(self, lower: Self) -> Self;
}

fn append<T>(higher: Option<Vec<T>>, lower: Option<Vec<T>>) -> Option<Vec<T>> {
    match higher {
        Some(mut values) => {
            values.extend(lower.into_iter().flatten());
            Some(values)
        }
        None => lower,
    }
}

type Names<T> = Option<Vec<T>>;

#[derive(CombineOptions)]
#[combine(share)]
struct Settings<T> {
    #[combine(append)]
    search_paths: Names<T>,
    #[combine(Option::or)]
    trusted_hosts: Names<T>,
}

#[test]
fn two_fields_of_the_same_type_can_inherit_differently() {
    let project = Settings {
        search_paths: Some(vec!["project"]),
        trusted_hosts: Some(vec![]),
    };
    let user = Settings {
        search_paths: Some(vec!["user"]),
        trusted_hosts: Some(vec!["example.org"]),
    };
    let effective = project.combine(user);
    assert_eq!(effective.search_paths, Some(vec!["project", "user"]));
    assert_eq!(effective.trusted_hosts, Some(vec![]));
}

#[derive(CombineOptions)]
struct Installer {
    #[combine(policy_from = Settings)]
    search_paths: Names<&'static str>,
    #[combine(append)]
    trusted_hosts: Names<&'static str>,
}

#[test]
fn explicit_policy_overrides_projection() {
    let project = Installer {
        search_paths: Some(vec!["project"]),
        trusted_hosts: Some(vec![]),
    };
    let user = Installer {
        search_paths: Some(vec!["user"]),
        trusted_hosts: Some(vec!["example.org"]),
    };
    let effective = project.combine(user);
    assert_eq!(effective.search_paths, Some(vec!["project", "user"]));
    assert_eq!(effective.trusted_hosts, Some(vec!["example.org"]));
}

#[derive(CombineOptions)]
struct Receipt {
    #[combine(Settings::merge_search_paths)]
    installed_paths: Names<&'static str>,
    #[combine(policy_from = Settings::<&str>)]
    trusted_hosts: Names<&'static str>,
}

#[test]
fn a_receipt_can_select_a_schema_policy_for_a_renamed_field() {
    let receipt = Receipt {
        installed_paths: Some(vec!["receipt"]),
        trusted_hosts: Some(vec![]),
    };
    let user = Receipt {
        installed_paths: Some(vec!["user"]),
        trusted_hosts: Some(vec!["example.org"]),
    };
    let effective = receipt.combine(user);
    assert_eq!(effective.installed_paths, Some(vec!["receipt", "user"]));
    assert_eq!(effective.trusted_hosts, Some(vec![]));
}
