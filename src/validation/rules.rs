#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    Required,
    Nullable,
    Text,
    Integer,
    Numeric,
    Boolean,
    Array,
    Email,
    Url,
    AlphaNum,
    In(Vec<String>),
    Exists(String, String),
    Unique(String, String),
    Between(String, String),
    Digits(String),
    DigitsBetween(String, String),
    Size(String),
    Max(String),
    Min(String),
    DateFormat(String),
    After(String),
    AfterOrEqual(String),
    BeforeOrEqual(String),
    RequiredWith(Vec<String>),
    RequiredWithout(Vec<String>),
    RequiredIf(String, Vec<String>),
    RequiredUnless(String, Vec<String>),
    DianDv(String),
    ResolutionSetting(Vec<String>),
}

impl Rule {
    fn parse(text: &str) -> Self {
        let (name, parameters) = text.split_once(':').unwrap_or((text, ""));
        let list: Vec<String> = parameters.split(',').map(str::to_owned).collect();
        let first = || list[0].clone();
        let second = || list.get(1).cloned().unwrap_or_default();
        let rest = || list[1..].to_vec();
        match name {
            "required" => Self::Required,
            "nullable" => Self::Nullable,
            "string" => Self::Text,
            "integer" => Self::Integer,
            "numeric" => Self::Numeric,
            "boolean" => Self::Boolean,
            "array" => Self::Array,
            "email" => Self::Email,
            "url" => Self::Url,
            "alpha_num" => Self::AlphaNum,
            "in" => Self::In(list),
            "exists" => Self::Exists(first(), second()),
            "unique" => Self::Unique(first(), second()),
            "between" => Self::Between(first(), second()),
            "digits" => Self::Digits(first()),
            "digits_between" => Self::DigitsBetween(first(), second()),
            "size" => Self::Size(first()),
            "max" => Self::Max(first()),
            "min" => Self::Min(first()),
            "date_format" => Self::DateFormat(parameters.to_owned()),
            "after" => Self::After(first()),
            "after_or_equal" => Self::AfterOrEqual(first()),
            "before_or_equal" => Self::BeforeOrEqual(first()),
            "required_with" => Self::RequiredWith(list),
            "required_without" => Self::RequiredWithout(list),
            "required_if" => Self::RequiredIf(first(), rest()),
            "required_unless" => Self::RequiredUnless(first(), rest()),
            "dian_dv" => Self::DianDv(first()),
            "resolution_setting" => Self::ResolutionSetting(list),
            unknown => panic!("validation rule {unknown} is not supported"),
        }
    }

    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Required => "required",
            Self::Nullable => "nullable",
            Self::Text => "string",
            Self::Integer => "integer",
            Self::Numeric => "numeric",
            Self::Boolean => "boolean",
            Self::Array => "array",
            Self::Email => "email",
            Self::Url => "url",
            Self::AlphaNum => "alpha_num",
            Self::In(_) => "in",
            Self::Exists(..) => "exists",
            Self::Unique(..) => "unique",
            Self::Between(..) => "between",
            Self::Digits(_) => "digits",
            Self::DigitsBetween(..) => "digits_between",
            Self::Size(_) => "size",
            Self::Max(_) => "max",
            Self::Min(_) => "min",
            Self::DateFormat(_) => "date_format",
            Self::After(_) => "after",
            Self::AfterOrEqual(_) => "after_or_equal",
            Self::BeforeOrEqual(_) => "before_or_equal",
            Self::RequiredWith(_) => "required_with",
            Self::RequiredWithout(_) => "required_without",
            Self::RequiredIf(..) => "required_if",
            Self::RequiredUnless(..) => "required_unless",
            Self::DianDv(_) => "dian_dv",
            Self::ResolutionSetting(_) => "resolution_setting",
        }
    }

    #[must_use]
    pub fn is_implicit(&self) -> bool {
        matches!(
            self,
            Self::Required
                | Self::RequiredWith(_)
                | Self::RequiredWithout(_)
                | Self::RequiredIf(..)
                | Self::RequiredUnless(..)
        )
    }

    #[must_use]
    pub fn with_indices(&self, indices: &[String]) -> Self {
        let field = |name: &String| {
            indices.iter().fold(name.clone(), |resolved, index| {
                resolved.replacen('*', index, 1)
            })
        };
        match self {
            Self::RequiredWith(fields) => Self::RequiredWith(fields.iter().map(field).collect()),
            Self::RequiredWithout(fields) => {
                Self::RequiredWithout(fields.iter().map(field).collect())
            }
            Self::RequiredIf(other, values) => Self::RequiredIf(field(other), values.clone()),
            Self::RequiredUnless(other, values) => {
                Self::RequiredUnless(field(other), values.clone())
            }
            Self::DianDv(other) => Self::DianDv(field(other)),
            Self::AfterOrEqual(other) => Self::AfterOrEqual(field(other)),
            other => other.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules {
    entries: Vec<(String, Vec<Rule>)>,
    messages: Vec<(String, String)>,
}

impl Rules {
    #[must_use]
    pub fn parse(text: &str, placeholders: &[(&str, Option<&str>)]) -> Self {
        let entries = text
            .lines()
            .filter_map(|line| line.trim().split_once(' '))
            .map(|(field, list)| {
                let rules = list
                    .trim()
                    .split('|')
                    .filter_map(|rule| resolve(rule, placeholders))
                    .map(|rule| Rule::parse(&rule))
                    .collect();
                (field.to_owned(), rules)
            })
            .collect();
        Self {
            entries,
            messages: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_messages(mut self, messages: &[(&str, &str)]) -> Self {
        self.messages = messages
            .iter()
            .map(|(key, message)| ((*key).to_owned(), (*message).to_owned()))
            .collect();
        self
    }

    pub fn custom_message(&self, attribute: &str, rule: &str) -> Option<&str> {
        self.messages
            .iter()
            .find(|(key, _)| key.rsplit_once('.') == Some((attribute, rule)))
            .map(|(_, message)| message.as_str())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &[Rule])> {
        self.entries
            .iter()
            .map(|(field, rules)| (field.as_str(), rules.as_slice()))
    }
}

fn resolve(rule: &str, placeholders: &[(&str, Option<&str>)]) -> Option<String> {
    placeholders
        .iter()
        .try_fold(rule.to_owned(), |resolved, (name, value)| {
            let marker = format!("{{{name}}}");
            match (resolved.contains(&marker), value) {
                (false, _) => Some(resolved),
                (true, Some(value)) => Some(resolved.replace(&marker, value)),
                (true, None) => None,
            }
        })
}
