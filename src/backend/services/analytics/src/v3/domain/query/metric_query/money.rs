use serde::{Deserialize, Serialize};
use thiserror::Error;

const CURRENCY_CODE_CHARS: usize = 3;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Money {
    currency: Currency,
    #[serde(default)]
    cents: bool,
}

impl Money {
    pub(crate) fn currency(&self) -> &Currency {
        &self.currency
    }

    pub(crate) fn cents(&self) -> bool {
        self.cents
    }

    pub(crate) fn fits_over<'c>(
        &self,
        read: impl IntoIterator<Item = &'c Currency>,
    ) -> Result<(), MoneyConflict> {
        let mut read = read.into_iter().peekable();
        let reads_money = read.peek().is_some();

        if let Some(other) = read.find(|currency| **currency != self.currency) {
            return Err(MoneyConflict::OtherCurrency {
                named: self.currency.clone(),
                read: other.clone(),
            });
        }
        if self.cents && reads_money {
            return Err(MoneyConflict::Cents);
        }

        Ok(())
    }
}

#[derive(Debug, Error)]
pub(crate) enum MoneyConflict {
    #[error(
        "names {}, but the value it reads is in {}; `money` labels a value and does not \
         convert it, so name {} or leave out `money`",
        .named.as_str(),
        .read.as_str(),
        .read.as_str()
    )]
    OtherCurrency { named: Currency, read: Currency },
    #[error(
        "takes no `cents`: the money it reads is already in whole units, so `cents` goes on the \
         field that reads the column in cents"
    )]
    Cents,
}

pub(crate) fn whole_units(cents: &str) -> String {
    format!("({cents} / 100)")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct Currency(String);

impl Currency {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Error)]
#[error("a `currency` is an ISO 4217 code of three capital letters, such as USD")]
pub(crate) struct CurrencyError;

impl TryFrom<String> for Currency {
    type Error = CurrencyError;

    fn try_from(code: String) -> Result<Self, Self::Error> {
        let fits =
            code.len() == CURRENCY_CODE_CHARS && code.bytes().all(|byte| byte.is_ascii_uppercase());

        if fits {
            Ok(Self(code))
        } else {
            Err(CurrencyError)
        }
    }
}

impl From<Currency> for String {
    fn from(currency: Currency) -> Self {
        currency.0
    }
}
