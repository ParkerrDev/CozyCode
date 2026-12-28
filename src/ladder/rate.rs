//! Keep an allocation of the subscription fee separate from the relative
//! cost of drawing on its limits. Neither is a bill for the next prompt.
use super::Billing;
use crate::PlanUsage;

#[derive(Clone, Copy, Debug, Default)]
pub struct Rate {
    share: Option<f64>,
    monthly: Option<u32>,
    multiple: Option<u16>,
    tier: u8,
    metered: bool,
}

impl Rate {
    #[must_use]
    pub fn new(plan: Option<&PlanUsage>, tier: Option<&str>) -> Self {
        let label = tier.unwrap_or_default().trim().to_ascii_lowercase();
        let monthly = plan.and_then(|p| p.monthly_cents);
        let share = if monthly == Some(0) {
            Some(0.)
        } else {
            plan.and_then(PlanUsage::fee_ratio)
        };
        // Only use a numeric allowance when the provider actually names it.
        let multiple = label
            .split(|c: char| !c.is_ascii_alphanumeric())
            .take(16)
            .find_map(|v| v.strip_suffix('x')?.parse::<u16>().ok().filter(|n| *n > 0));
        let tier = match label.split_whitespace().next() {
            Some("max" | "ultra") => 3,
            Some("pro") => 2,
            Some("plus" | "prolite") => 1,
            _ => 0,
        };
        Self {
            share,
            monthly,
            multiple,
            tier,
            metered: matches!(
                label.as_str(),
                "api" | "api key" | "metered" | "pay as you go"
            ),
        }
    }

    #[must_use]
    pub fn billing(self, base: Billing) -> Billing {
        if self.metered && base == Billing::Included {
            Billing::Metered
        } else {
            base
        }
    }

    /// Estimated allocation per benchmark task. Unknown usage is not free.
    #[must_use]
    pub fn allocated(self, base: Billing, price: Option<f64>) -> Option<f64> {
        match self.billing(base) {
            Billing::Included if self.share == Some(0.) => Some(0.),
            Billing::Included => {
                let net = price? * self.share?;
                net.is_finite().then_some(net)
            }
            Billing::Metered => price,
            Billing::Free => Some(0.),
            Billing::Local => None,
        }
    }

    /// Relative weight only. Preserve a quota cost even at a zero fee.
    pub(super) fn weight(self, base: Billing) -> f64 {
        match self.billing(base) {
            Billing::Included => {
                let capacity = f64::from(self.multiple.unwrap_or(1));
                self.share
                    .unwrap_or(super::INCLUDED / capacity)
                    .max(0.001 / capacity)
            }
            Billing::Metered => 1.,
            Billing::Free => 0.001,
            Billing::Local => 0.000_1,
        }
    }

    /// Break equal subscription costs by the reported tier, then net fee.
    pub(super) fn tie(self, base: Billing) -> (std::cmp::Reverse<u8>, u32) {
        if self.billing(base) == Billing::Included {
            (
                std::cmp::Reverse(self.tier),
                self.monthly.unwrap_or(u32::MAX),
            )
        } else {
            (std::cmp::Reverse(0), u32::MAX)
        }
    }
}
