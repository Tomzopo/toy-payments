//! Writes account balances as CSV.

use std::io;

use rust_decimal::Decimal;
use serde::{Serialize, Serializer};

use crate::{
    account::Account,
    ids::ClientId,
    transaction::{AMOUNT_PRECISION, AMOUNT_ROUNDING},
};

/// Writes a `client, available, held, total, locked` header, then one row per
/// account in the order given.
///
/// Takes `(&ClientId, &Account)` pairs so a `BTreeMap<ClientId, Account>` can
/// be passed with `.iter()`, giving rows sorted by client.
///
/// # Errors
///
/// Returns an error if writing to `output` fails, e.g. a closed pipe or a full
/// disk.
pub fn write_accounts<'a, W: io::Write>(
    output: W,
    accounts: impl IntoIterator<Item = (&'a ClientId, &'a Account)>,
) -> csv::Result<()> {
    // Header written by hand: serde only emits it with the first row, so an
    // empty account list would otherwise produce no output at all.
    let mut writer = csv::WriterBuilder::new()
        .has_headers(false)
        .from_writer(output);
    writer.write_record(HEADER)?;
    for row in accounts.into_iter().map(AccountRow::from) {
        writer.serialize(row)?;
    }
    writer.flush()?;
    Ok(())
}

/// Must match [`AccountRow`]'s field order, since rows are written without
/// serde's automatic header.
const HEADER: [&str; 5] = ["client", "available", "held", "total", "locked"];

/// One output row. Kept separate from [`Account`] so the account type has no
/// serialization concerns, and `total` is calculated in one place.
#[derive(Serialize)]
struct AccountRow {
    client: ClientId,
    #[serde(serialize_with = "serialize_amount")]
    available: Decimal,
    #[serde(serialize_with = "serialize_amount")]
    held: Decimal,
    #[serde(serialize_with = "serialize_amount")]
    total: Decimal,
    locked: bool,
}

/// Built from a `BTreeMap<ClientId, Account>` entry, as yielded by `.iter()`.
impl From<(&ClientId, &Account)> for AccountRow {
    fn from((&client, account): (&ClientId, &Account)) -> Self {
        Self {
            client,
            available: account.available(),
            held: account.held(),
            total: account.total(),
            locked: account.is_locked(),
        }
    }
}

/// Serializes a [`Decimal`] with exactly [`AMOUNT_PRECISION`] decimal places,
/// e.g. `1.5` -> `1.5000`, matching the input precision.
fn serialize_amount<S: Serializer>(amount: &Decimal, s: S) -> Result<S::Ok, S::Error> {
    let mut amount = amount.round_dp_with_strategy(AMOUNT_PRECISION, AMOUNT_ROUNDING);
    amount.rescale(AMOUNT_PRECISION);
    s.collect_str(&amount)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use rstest::rstest;
    use rust_decimal_macros::dec;

    use super::*;

    fn write(accounts: &BTreeMap<ClientId, Account>) -> String {
        let mut out = Vec::new();
        write_accounts(&mut out, accounts.iter()).expect("write");
        String::from_utf8(out).expect("utf8")
    }

    /// Writes a single unlocked account with `available` set and no held
    /// funds, and returns its `available` column.
    fn written_available(available: Decimal) -> String {
        let accounts = BTreeMap::from([(
            ClientId(1),
            Account::with_balances(available, dec!(0), false),
        )]);
        let out = write(&accounts);
        let row = out.lines().nth(1).expect("data row");
        row.split(',').nth(1).expect("available column").to_owned()
    }

    #[test]
    fn writes_accounts_sorted_by_client() {
        let accounts = BTreeMap::from([
            (
                ClientId(2),
                Account::with_balances(dec!(4.0), dec!(0), false),
            ),
            (
                ClientId(1),
                Account::with_balances(dec!(3.5), dec!(0), false),
            ),
        ]);
        assert_eq!(
            write(&accounts),
            "client,available,held,total,locked\n1,3.5000,0.0000,3.5000,false\n2,4.0000,0.0000,4.\
             0000,false\n"
        );
    }

    #[test]
    fn writes_held_funds_negative_balances_and_locked_accounts() {
        let accounts = BTreeMap::from([
            (
                ClientId(1),
                Account::with_balances(dec!(-10), dec!(10), false),
            ),
            (
                ClientId(2),
                Account::with_balances(dec!(-3.5), dec!(0), true),
            ),
        ]);
        assert_eq!(
            write(&accounts),
            "client,available,held,total,locked\n1,-10.0000,10.0000,0.0000,false\n2,-3.5000,0.\
             0000,-3.5000,true\n"
        );
    }

    #[test]
    fn no_accounts_writes_only_the_header() {
        assert_eq!(
            write(&BTreeMap::new()),
            "client,available,held,total,locked\n"
        );
    }

    #[rstest]
    #[case::integer(dec!(1), "1.0000")]
    #[case::zero(dec!(0), "0.0000")]
    #[case::one_decimal_place(dec!(1.5), "1.5000")]
    #[case::four_decimal_places(dec!(1.2345), "1.2345")]
    #[case::more_than_four_is_rounded(dec!(1.23456), "1.2346")]
    #[case::midpoint_rounds_down_to_even(dec!(1.23445), "1.2344")]
    #[case::midpoint_rounds_up_to_even(dec!(1.23455), "1.2346")]
    #[case::negative(dec!(-2.5), "-2.5000")]
    #[case::trailing_zeros_trimmed_then_padded(dec!(3.10000000), "3.1000")]
    fn amounts_are_written_with_four_decimal_places(
        #[case] input: Decimal,
        #[case] expected: &str,
    ) {
        assert_eq!(written_available(input), expected);
    }
}
