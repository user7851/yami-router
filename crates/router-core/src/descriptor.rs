use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExtensionVersion {
    pub id: String,
    pub major: u32,
    pub minor: u32,
    pub required: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModuleDescriptor {
    pub module_id: String,
    pub capabilities: Vec<String>,
    pub extensions: Vec<ExtensionVersion>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DescriptorPolicy {
    pub configured_module_id: String,
    pub allowed_capabilities: BTreeSet<String>,
    pub required_capabilities: BTreeSet<String>,
    pub supported_extensions: BTreeMap<String, (u32, u32)>,
    pub required_extensions: BTreeMap<String, (u32, u32)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AcceptedDescriptor {
    module_id: String,
    capabilities: BTreeSet<String>,
    extensions: BTreeMap<String, (u32, u32)>,
}

impl AcceptedDescriptor {
    pub fn module_id(&self) -> &str {
        &self.module_id
    }

    pub fn capabilities(&self) -> &BTreeSet<String> {
        &self.capabilities
    }

    pub fn extensions(&self) -> &BTreeMap<String, (u32, u32)> {
        &self.extensions
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DescriptorValidationError {
    EmptyConfiguredIdentity,
    IdentityMismatch,
    DuplicateCapability,
    DuplicateExtension,
    MissingRequiredCapability,
    MissingRequiredExtension,
    IncompatibleRequiredExtension,
    UnsupportedRequiredExtension,
}

impl std::fmt::Display for DescriptorValidationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::EmptyConfiguredIdentity => "configured module identity must not be empty",
            Self::IdentityMismatch => "module descriptor identity does not match configuration",
            Self::DuplicateCapability => "module descriptor contains a duplicate capability",
            Self::DuplicateExtension => "module descriptor contains a duplicate extension",
            Self::MissingRequiredCapability => "module descriptor lacks a required capability",
            Self::MissingRequiredExtension => "module descriptor lacks a required extension",
            Self::IncompatibleRequiredExtension => {
                "module descriptor has an incompatible required extension version"
            }
            Self::UnsupportedRequiredExtension => {
                "module descriptor requires an extension not supported by configuration"
            }
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for DescriptorValidationError {}

impl DescriptorPolicy {
    pub fn validate(
        &self,
        descriptor: &ModuleDescriptor,
    ) -> Result<AcceptedDescriptor, DescriptorValidationError> {
        if self.configured_module_id.is_empty() {
            return Err(DescriptorValidationError::EmptyConfiguredIdentity);
        }
        if descriptor.module_id != self.configured_module_id {
            return Err(DescriptorValidationError::IdentityMismatch);
        }

        let mut advertised_extensions = BTreeMap::new();
        for extension in &descriptor.extensions {
            if advertised_extensions
                .insert(extension.id.as_str(), (extension.major, extension.minor))
                .is_some()
            {
                return Err(DescriptorValidationError::DuplicateExtension);
            }
            if extension.required && !self.supported_extensions.contains_key(&extension.id) {
                return Err(DescriptorValidationError::UnsupportedRequiredExtension);
            }
        }

        let mut advertised_capabilities = BTreeSet::new();
        for capability in &descriptor.capabilities {
            if !advertised_capabilities.insert(capability.as_str()) {
                return Err(DescriptorValidationError::DuplicateCapability);
            }
        }
        let capabilities = advertised_capabilities
            .intersection(
                &self
                    .allowed_capabilities
                    .iter()
                    .map(String::as_str)
                    .collect(),
            )
            .map(|capability| (*capability).to_owned())
            .collect::<BTreeSet<_>>();
        if !self.required_capabilities.is_subset(&capabilities) {
            return Err(DescriptorValidationError::MissingRequiredCapability);
        }

        let mut extensions = BTreeMap::new();
        for (id, (required_major, required_minor)) in &self.required_extensions {
            let (major, minor) = advertised_extensions
                .get(id.as_str())
                .copied()
                .ok_or(DescriptorValidationError::MissingRequiredExtension)?;
            let (supported_major, supported_minor) = self
                .supported_extensions
                .get(id)
                .copied()
                .ok_or(DescriptorValidationError::UnsupportedRequiredExtension)?;
            if major != *required_major
                || minor < *required_minor
                || major != supported_major
                || minor > supported_minor
            {
                return Err(DescriptorValidationError::IncompatibleRequiredExtension);
            }
            extensions.insert(id.clone(), (major, minor));
        }

        for extension in &descriptor.extensions {
            let Some((supported_major, supported_minor)) =
                self.supported_extensions.get(&extension.id)
            else {
                continue;
            };
            if extension.major != *supported_major || extension.minor > *supported_minor {
                if extension.required || self.required_extensions.contains_key(&extension.id) {
                    return Err(DescriptorValidationError::IncompatibleRequiredExtension);
                }
                continue;
            }
            if let Some((required_major, required_minor)) =
                self.required_extensions.get(&extension.id)
            {
                if extension.major != *required_major || extension.minor < *required_minor {
                    return Err(DescriptorValidationError::IncompatibleRequiredExtension);
                }
            }
            extensions.insert(extension.id.clone(), (extension.major, extension.minor));
        }

        Ok(AcceptedDescriptor {
            module_id: descriptor.module_id.clone(),
            capabilities,
            extensions,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::{DescriptorPolicy, DescriptorValidationError, ExtensionVersion, ModuleDescriptor};

    fn set(values: &[&str]) -> BTreeSet<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    fn policy() -> DescriptorPolicy {
        DescriptorPolicy {
            configured_module_id: "module-a".to_owned(),
            allowed_capabilities: set(&["tools", "events"]),
            required_capabilities: set(&["tools"]),
            supported_extensions: BTreeMap::from([("delivery-v1".to_owned(), (1, 4))]),
            required_extensions: BTreeMap::from([("delivery-v1".to_owned(), (1, 2))]),
        }
    }

    fn descriptor() -> ModuleDescriptor {
        ModuleDescriptor {
            module_id: "module-a".to_owned(),
            capabilities: vec!["tools".to_owned(), "events".to_owned(), "admin".to_owned()],
            extensions: vec![
                ExtensionVersion {
                    id: "delivery-v1".to_owned(),
                    major: 1,
                    minor: 3,
                    required: true,
                },
                ExtensionVersion {
                    id: "unknown-optional".to_owned(),
                    major: 7,
                    minor: 0,
                    required: false,
                },
            ],
        }
    }

    #[test]
    fn validates_identity_and_intersects_capabilities_with_allowlist() {
        let accepted = policy().validate(&descriptor()).unwrap();
        assert_eq!(accepted.module_id(), "module-a");
        assert_eq!(accepted.capabilities(), &set(&["tools", "events"]));
        assert_eq!(accepted.extensions().get("delivery-v1"), Some(&(1, 3)));
        assert!(!accepted.extensions().contains_key("unknown-optional"));
    }

    #[test]
    fn denies_identity_mismatch_or_missing_required_capability() {
        let mut candidate = descriptor();
        candidate.module_id = "other-module".to_owned();
        assert_eq!(
            policy().validate(&candidate),
            Err(DescriptorValidationError::IdentityMismatch)
        );

        let mut candidate = descriptor();
        candidate
            .capabilities
            .retain(|capability| capability != "tools");
        assert_eq!(
            policy().validate(&candidate),
            Err(DescriptorValidationError::MissingRequiredCapability)
        );
    }

    #[test]
    fn rejects_duplicate_capabilities() {
        let mut candidate = descriptor();
        candidate.capabilities.push("tools".to_owned());
        assert_eq!(
            policy().validate(&candidate),
            Err(DescriptorValidationError::DuplicateCapability)
        );
    }

    #[test]
    fn rejects_missing_or_incompatible_required_extension() {
        let mut candidate = descriptor();
        candidate.extensions.clear();
        assert_eq!(
            policy().validate(&candidate),
            Err(DescriptorValidationError::MissingRequiredExtension)
        );

        let mut candidate = descriptor();
        candidate.extensions[0].major = 2;
        assert_eq!(
            policy().validate(&candidate),
            Err(DescriptorValidationError::IncompatibleRequiredExtension)
        );

        let mut candidate = descriptor();
        candidate.extensions[0].minor = 5;
        assert_eq!(
            policy().validate(&candidate),
            Err(DescriptorValidationError::IncompatibleRequiredExtension)
        );
    }

    #[test]
    fn rejects_unrecognized_required_extension() {
        let mut candidate = descriptor();
        candidate.extensions.push(ExtensionVersion {
            id: "unknown-required".to_owned(),
            major: 1,
            minor: 0,
            required: true,
        });
        assert_eq!(
            policy().validate(&candidate),
            Err(DescriptorValidationError::UnsupportedRequiredExtension)
        );
    }

    #[test]
    fn rejects_duplicate_advertised_extensions() {
        let mut candidate = descriptor();
        candidate.extensions.push(candidate.extensions[0].clone());
        assert_eq!(
            policy().validate(&candidate),
            Err(DescriptorValidationError::DuplicateExtension)
        );
    }
}
