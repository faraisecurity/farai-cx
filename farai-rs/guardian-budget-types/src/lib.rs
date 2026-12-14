//! Serde configuration types for Guardian elastic context budgeting.
//!
//! These types are pure configuration: they carry no model-facing text and no
//! composition logic. Both the client-side configuration loader (`farai-core-config`)
//! and the harness-side composition crate (`farai-guardian-context`) use them, so
//! they live here rather than in either consumer.

/// Conservative input ceiling when the model catalog has no authoritative window.
pub const DEFAULT_MAX_INPUT_TOKENS: usize = 128_000;

/// Shared cap for instruction evidence sections in elastic fallbacks.
pub const MAX_INSTRUCTION_TOKENS: usize = 900;

/// Synchronous-profile transcript entry caps used by elastic fallbacks.
/// `farai-guardian-context` builds its synchronous context profile from the same
/// constants so the fallback and the profile cannot drift apart.
pub const SYNC_MESSAGE_ENTRY_TOKENS: usize = 5_000;
pub const SYNC_TOOL_ENTRY_TOKENS: usize = 1_000;

/// Section policies named for the source section that owns the evidence.
/// Transcript evidence uses separate allocation groups within one collection section.
/// Entry caps apply to section text; minimum allocations include Required usage.
#[derive(
    Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ElasticSection {
    TranscriptMessages,
    TranscriptTools,
    TranscriptSelectedExecResults,
    TranscriptAudio,
    #[serde(alias = "root_messages")]
    RootConversationMessages,
    #[serde(alias = "retained_instructions")]
    RetainedUserInstructions,
    #[serde(alias = "user_answers")]
    TrustedUserAnswers,
    #[serde(alias = "sender_messages")]
    SenderUserMessages,
    #[serde(
        alias = "tool_descriptions",
        alias = "planned_action_tool_descriptions"
    )]
    PlannedAction,
    PreviousReviews,
    TrustedTools,
    TrustedSkills,
    #[serde(alias = "images")]
    TranscriptImages,
    #[serde(alias = "repl_evidence")]
    NodeReplEvidence,
    PermissionContext,
}

impl ElasticSection {
    const ALL: &[Self] = &[
        Self::TranscriptMessages,
        Self::TranscriptTools,
        Self::TranscriptSelectedExecResults,
        Self::TranscriptAudio,
        Self::RootConversationMessages,
        Self::RetainedUserInstructions,
        Self::TrustedUserAnswers,
        Self::SenderUserMessages,
        Self::PlannedAction,
        Self::PreviousReviews,
        Self::TrustedTools,
        Self::TrustedSkills,
        Self::TranscriptImages,
        Self::NodeReplEvidence,
        Self::PermissionContext,
    ];
}

/// Per-group elastic limits, validated when decoded; not an activation switch.
/// Entry caps apply to supporting text and synchronous MCP planned-action JSON.
/// Omitted groups use the synchronous entry caps,
/// reserving one capped entry as their minimum. Selected exec results and audio use their
/// dedicated groups only when configured.
#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElasticBudgetConfig {
    /// Exact nested Code Mode names selected by the host for the exec result reservation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected_exec_tool_names: Vec<String>,
    #[serde(default)]
    pub sections: std::collections::BTreeMap<ElasticSection, ElasticSectionLimits>,
}

impl ElasticBudgetConfig {
    /// Built-in policy for synchronous reviews without a host override.
    pub fn synchronous() -> Result<Self, ElasticSectionLimitsError> {
        use ElasticSection as Section;

        let mut policy = Self::default();
        for (section, total, entry) in [
            (Section::TranscriptMessages, 20_000, 5_000),
            (Section::TranscriptTools, 10_000, 1_000),
            (Section::RootConversationMessages, 16_000, 1_000),
            (Section::NodeReplEvidence, 12_000, 6_000),
        ] {
            let limits =
                ElasticSectionLimits::new(total, entry)?.with_max_total_section_tokens(total)?;
            policy.sections.insert(section, limits);
        }
        for (section, minimum, entry) in [
            (Section::RetainedUserInstructions, 16_000, 900),
            (Section::TrustedUserAnswers, 8_000, 8_000),
            (Section::SenderUserMessages, 8_000, 8_000),
            (Section::PlannedAction, 4_000, 4_000),
            (Section::PreviousReviews, 8_000, 8_000),
            (Section::TrustedTools, 2_000, 2_000),
            (Section::TrustedSkills, 2_000, 2_000),
            (Section::TranscriptImages, 20_000, 9_000),
            (Section::PermissionContext, 2_000, 2_000),
        ] {
            policy
                .sections
                .insert(section, ElasticSectionLimits::new(minimum, entry)?);
        }
        Ok(policy)
    }

    /// Nested tools whose enclosing exec outputs have a dedicated reservation.
    pub fn selected_exec_tools(&self) -> &[String] {
        if self
            .sections
            .contains_key(&ElasticSection::TranscriptSelectedExecResults)
        {
            &self.selected_exec_tool_names
        } else {
            &[]
        }
    }

    /// Includes fallback policies for sections omitted from the configured map.
    pub fn total_minimum_tokens(&self) -> u128 {
        ElasticSection::ALL
            .iter()
            .copied()
            .map(|section| self.section_limits(section).min_total_section_tokens() as u128)
            .sum()
    }

    /// The sum of section reservations cannot exceed the nominal Guardian input budget.
    pub fn validate(&self) -> Result<(), MinimumTotalExceededError> {
        let total = self.total_minimum_tokens();
        if total > DEFAULT_MAX_INPUT_TOKENS as u128 {
            return Err(MinimumTotalExceededError { total });
        }
        Ok(())
    }

    /// Returns the configured limits or the default for an omitted section.
    pub fn section_limits(&self, section: ElasticSection) -> ElasticSectionLimits {
        self.sections.get(&section).copied().unwrap_or_else(|| {
            let tokens = match section {
                ElasticSection::TranscriptMessages => SYNC_MESSAGE_ENTRY_TOKENS,
                ElasticSection::TranscriptTools => SYNC_TOOL_ENTRY_TOKENS,
                ElasticSection::TranscriptSelectedExecResults | ElasticSection::TranscriptAudio => {
                    0
                }
                _ => MAX_INSTRUCTION_TOKENS,
            };
            ElasticSectionLimits {
                min_total_section_tokens: tokens,
                max_section_entry_tokens: tokens,
                max_total_section_tokens: None,
            }
        })
    }
}

/// Section reservation, allocation ceiling and per-entry text allowance.
/// The minimum funds either priority, choosing Required records first. Unused
/// capacity is shared between sections up to each maximum, with both priorities eligible.
/// Preparation must cap text entries once, including framing and omission markers,
/// before measuring demand. Entries that fit keep their original representation.
/// A logical entry can span multiple bounded text parts at delivery.
/// Exact actions use protected global space. Opaque native payloads and images stay
/// whole and use section/global space rather than the text entry cap.
/// Section minimums stay fixed and sum to at most DEFAULT_MAX_INPUT_TOKENS.
/// Admission fails if their demand-capped reservations cannot fit after crediting
/// complete selected duplicates. Only the headroom between each minimum and
/// maximum is scaled to the remaining budget.
/// Actual request admission still accounts for history, framing and exact actions.
/// The shared recorder also uses the retained-instructions entry limit.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub struct ElasticSectionLimits {
    min_total_section_tokens: usize,
    max_section_entry_tokens: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_total_section_tokens: Option<usize>,
}

impl ElasticSectionLimits {
    /// A section must reserve room for at least one capped entry, which can span text parts.
    pub fn new(
        min_total_section_tokens: usize,
        max_section_entry_tokens: usize,
    ) -> Result<Self, ElasticSectionLimitsError> {
        if min_total_section_tokens == 0 || max_section_entry_tokens == 0 {
            return Err(ElasticSectionLimitsError::ZeroTokens);
        }
        if max_section_entry_tokens > min_total_section_tokens {
            return Err(ElasticSectionLimitsError::EntryExceedsMinimum);
        }
        Ok(Self {
            min_total_section_tokens,
            max_section_entry_tokens,
            max_total_section_tokens: None,
        })
    }

    /// Sets the section's allocation ceiling.
    /// Absence leaves the global request budget as the upper bound.
    pub fn with_max_total_section_tokens(
        mut self,
        maximum: usize,
    ) -> Result<Self, ElasticSectionLimitsError> {
        if maximum < self.min_total_section_tokens {
            return Err(ElasticSectionLimitsError::MaximumBelowMinimum);
        }
        self.max_total_section_tokens = Some(maximum);
        Ok(self)
    }

    pub fn max_total_section_tokens(self) -> Option<usize> {
        self.max_total_section_tokens
    }

    pub fn min_total_section_tokens(self) -> usize {
        self.min_total_section_tokens
    }

    pub fn max_section_entry_tokens(self) -> usize {
        self.max_section_entry_tokens
    }
}

impl<'de> serde::Deserialize<'de> for ElasticSectionLimits {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            min_total_section_tokens: usize,
            max_section_entry_tokens: usize,
            max_total_section_tokens: Option<usize>,
        }

        let fields = Fields::deserialize(deserializer)?;
        let limits = Self::new(
            fields.min_total_section_tokens,
            fields.max_section_entry_tokens,
        )
        .map_err(serde::de::Error::custom)?;
        fields
            .max_total_section_tokens
            .map_or(Ok(limits), |maximum| {
                limits.with_max_total_section_tokens(maximum)
            })
            .map_err(serde::de::Error::custom)
    }
}

/// Invalid elastic limits cannot enter preparation through construction or decoding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ElasticSectionLimitsError {
    ZeroTokens,
    EntryExceedsMinimum,
    MaximumBelowMinimum,
}

impl std::fmt::Display for ElasticSectionLimitsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ZeroTokens => {
                formatter.write_str("elastic section token limits must be greater than zero")
            }
            Self::EntryExceedsMinimum => formatter
                .write_str("min_total_section_tokens must be at least max_section_entry_tokens"),
            Self::MaximumBelowMinimum => formatter
                .write_str("max_total_section_tokens must be at least min_total_section_tokens"),
        }
    }
}

impl std::error::Error for ElasticSectionLimitsError {}

/// Configured section reservations exceed the nominal input budget.
/// The display text matches the harness `SectionError` rendering byte-for-byte.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MinimumTotalExceededError {
    pub total: u128,
}

impl std::fmt::Display for MinimumTotalExceededError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let total = self.total;
        write!(
            formatter,
            "elastic section minimums total {total} tokens, exceeding the limit of {DEFAULT_MAX_INPUT_TOKENS}"
        )
    }
}

impl std::error::Error for MinimumTotalExceededError {}

/// Evidence budgeting policy; persistent byte bounds remain independent of request allocation.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ContextBudgeting {
    /// Preserve existing per-section request selection.
    #[default]
    Fixed,
    /// Defer transcript selection and entry caps to configured allocation.
    Elastic,
}
