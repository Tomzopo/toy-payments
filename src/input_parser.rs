use std::{error, fmt, io, iter};

use csv::{ReaderBuilder, StringRecord, Trim};

use crate::transaction::{Transaction, TransactionError, TransactionRecord};

/// Why a row couldn't be read as a [`Transaction`].
#[derive(Debug)]
pub enum ParseError {
    /// Malformed CSV, or a field that didn't parse (unknown type, bad
    /// number). The error carries the row's position.
    Csv(csv::Error),
    /// A well-formed row that breaks a transaction rule.
    Invalid { line: u64, err: TransactionError },
    /// More fields than the input has columns. Usually a stray delimiter, as
    /// in a thousands separator (`1,000.00`), which would otherwise read as a
    /// smaller amount plus an ignored extra column.
    TooManyFields { line: u64, found: usize },
}

impl ParseError {
    /// The input itself couldn't be read (e.g. a disk or network failure), as
    /// opposed to one bad row. Nothing after this can be trusted, so callers
    /// should stop instead of skipping it.
    pub fn is_read_failure(&self) -> bool {
        matches!(self, Self::Csv(err) if err.is_io_error())
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Csv(err) => err.fmt(f),
            Self::Invalid { line, err } => write!(f, "line {line}: {err}"),
            Self::TooManyFields { line, found } => {
                write!(f, "line {line}: {found} fields, expected at most {COLUMNS}")
            }
        }
    }
}

impl error::Error for ParseError {}

impl From<csv::Error> for ParseError {
    fn from(err: csv::Error) -> Self {
        Self::Csv(err)
    }
}

/// The input columns: type, client, tx and amount.
const COLUMNS: usize = 4;

/// Reads transactions from CSV, skipping the header row.
///
/// Yields one result per row, so a bad row can be reported and skipped
/// without losing the rest.
pub fn read_transactions<R: io::Read>(
    input: R,
) -> impl Iterator<Item = Result<Transaction, ParseError>> {
    let mut reader = ReaderBuilder::new()
        .trim(Trim::All)
        // Dispute, resolve and chargeback rows may leave off the amount. Rows
        // with too many fields are rejected in `parse_record`.
        .flexible(true)
        // Every field is a word or a number, so quoting is never needed. With
        // quoting on, one stray `"` opens a field that swallows every
        // following row until the next `"`, silently dropping valid rows. Off,
        // a quote is just an invalid character in its own row.
        .quoting(false)
        .from_reader(Lowercase(input));
    // A header that fails to read fails again on the first row, so it's
    // reported there.
    let headers = reader.headers().ok().cloned();
    // Reused for every row, so reading doesn't allocate per row.
    let mut record = StringRecord::new();

    iter::from_fn(move || match reader.read_record(&mut record) {
        Ok(true) => Some(parse_record(&record, headers.as_ref())),
        Ok(false) => None,
        Err(err) => Some(Err(err.into())),
    })
}

fn parse_record(
    record: &StringRecord,
    headers: Option<&StringRecord>,
) -> Result<Transaction, ParseError> {
    #[expect(
        clippy::expect_used,
        reason = "csv::Reader sets a position on every record it reads"
    )]
    let line = record
        .position()
        .expect("records read by a Reader have a position")
        .line();
    if record.len() > COLUMNS {
        return Err(ParseError::TooManyFields {
            line,
            found: record.len(),
        });
    }
    let parsed: TransactionRecord = record.deserialize(headers)?;
    Transaction::try_from(parsed).map_err(|err| ParseError::Invalid { line, err })
}

/// Lowercases ASCII as it's read, so `Deposit` and `DEPOSIT` match `deposit`.
///
/// Applies to the whole input, not just the type column. Fine while every
/// other field is numeric, but a free-text column would be lowercased too.
struct Lowercase<R>(R);

impl<R: io::Read> io::Read for Lowercase<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(buf)?;
        buf[..n].make_ascii_lowercase();
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use rust_decimal::Decimal;
    use rust_decimal_macros::dec;

    use super::*;
    use crate::{
        ids::{ClientId, TransactionId},
        transaction::TransactionKind::{self, *},
    };

    /// The header exactly as written in the spec.
    const HEADER_ROW: &str = "type, client, tx, amount";

    fn parse(input: &str) -> Result<Vec<Transaction>, ParseError> {
        read_transactions(input.as_bytes()).collect()
    }

    /// Parses `rows` underneath the standard header.
    fn parse_rows(rows: &[&str]) -> Result<Vec<Transaction>, ParseError> {
        parse(&format!("{HEADER_ROW}\n{}\n", rows.join("\n")))
    }

    fn transaction(client: u16, tx: u32, kind: TransactionKind) -> Transaction {
        Transaction {
            client: ClientId(client),
            tx: TransactionId(tx),
            kind,
        }
    }

    fn deposit(client: u16, tx: u32, amount: Decimal) -> Transaction {
        transaction(client, tx, Deposit { amount })
    }

    fn withdrawal(client: u16, tx: u32, amount: Decimal) -> Transaction {
        transaction(client, tx, Withdrawal { amount })
    }

    fn dispute(client: u16, tx: u32) -> Transaction {
        transaction(client, tx, Dispute)
    }

    fn resolve(client: u16, tx: u32) -> Transaction {
        transaction(client, tx, Resolve)
    }

    fn chargeback(client: u16, tx: u32) -> Transaction {
        transaction(client, tx, Chargeback)
    }

    #[rstest]
    #[case::deposits_and_withdrawals(
        &[
            "deposit, 1, 1, 1.0",
            "deposit, 2, 2, 4.0",
            "deposit, 1, 3, 3.0",
            "withdrawal, 1, 4, 0.5",
            "withdrawal, 2, 5, 6.0",
        ],
        vec![
            deposit(1, 1, dec!(1.0)),
            deposit(2, 2, dec!(4.0)),
            deposit(1, 3, dec!(3.0)),
            withdrawal(1, 4, dec!(0.5)),
            withdrawal(2, 5, dec!(6.0)),
        ],
    )]
    #[case::amount_empty_or_missing(
        &["dispute, 1, 1,", "resolve, 1, 1", "chargeback, 1, 1,"],
        vec![dispute(1, 1), resolve(1, 1), chargeback(1, 1)],
    )]
    #[case::no_whitespace(&["deposit,1,1,1.0"], vec![deposit(1, 1, dec!(1.0))])]
    #[case::extra_whitespace(&["  deposit ,\t1, 1 ,  1.0  "], vec![deposit(1, 1, dec!(1.0))])]
    #[case::capitalised_type(&["Deposit, 1, 1, 1.0"], vec![deposit(1, 1, dec!(1.0))])]
    #[case::uppercase_type(&["WITHDRAWAL, 1, 1, 1.0"], vec![withdrawal(1, 1, dec!(1.0))])]
    #[case::mixed_case_type(&["ChargeBack, 1, 1"], vec![chargeback(1, 1)])]
    #[case::whole_number_amount(&["deposit, 1, 1, 5"], vec![deposit(1, 1, dec!(5))])]
    #[case::leading_and_trailing_zeros(&["deposit, 1, 1, 0001.2300"], vec![deposit(1, 1, dec!(1.23))])]
    #[case::whitespace_only_amount(&["dispute, 1, 1,    "], vec![dispute(1, 1)])]
    #[case::four_decimal_places(&["deposit, 1, 1, 1.2345"], vec![deposit(1, 1, dec!(1.2345))])]
    #[case::max_client_and_tx_ids(
        &["deposit, 65535, 4294967295, 1.0"],
        vec![deposit(u16::MAX, u32::MAX, dec!(1.0))],
    )]
    #[case::scientific_notation(&["deposit, 1, 1, 1e3"], vec![deposit(1, 1, dec!(1000))])]
    #[case::blank_lines_are_skipped(
        &["deposit, 1, 1, 1.0", "", "deposit, 1, 2, 2.0"],
        vec![deposit(1, 1, dec!(1.0)), deposit(1, 2, dec!(2.0))],
    )]
    #[case::no_rows(&[], vec![])]
    fn parses_valid_rows(#[case] rows: &[&str], #[case] expected: Vec<Transaction>) {
        assert_eq!(parse_rows(rows).expect("rows should parse"), expected);
    }

    #[rstest]
    #[case::windows_line_endings("type,client,tx,amount\r\ndeposit, 1, 1, 1.0\r\n")]
    #[case::no_trailing_newline("type,client,tx,amount\ndeposit, 1, 1, 1.0")]
    #[case::header_with_spaces("type, client, tx, amount\ndeposit, 1, 1, 1.0\n")]
    #[case::header_with_extra_whitespace("  type ,\tclient, tx ,  amount  \ndeposit, 1, 1, 1.0\n")]
    fn accepts_layout_variations(#[case] input: &str) {
        assert_eq!(
            parse(input).expect("input should parse"),
            vec![deposit(1, 1, dec!(1.0))]
        );
    }

    #[rstest]
    #[case::unknown_type("transfer, 1, 1, 1.0")]
    #[case::negative_client("deposit, -1, 1, 1.0")]
    #[case::client_overflows_u16("deposit, 65536, 1, 1.0")]
    #[case::tx_overflows_u32("deposit, 1, 4294967296, 1.0")]
    #[case::non_numeric_amount("deposit, 1, 1, abc")]
    #[case::missing_tx("deposit, 1")]
    #[case::quoted_thousands_separator("deposit,1,1,\"1,000.0\"")]
    #[case::quoted_amount("deposit,1,1,\"1.0\"")]
    #[case::deposit_without_an_amount("deposit, 1, 1,")]
    #[case::withdrawal_without_an_amount("withdrawal, 1, 1")]
    #[case::dispute_with_an_amount("dispute, 1, 1, 5.0")]
    #[case::resolve_with_an_amount("resolve, 1, 1, 5.0")]
    #[case::chargeback_with_an_amount("chargeback, 1, 1, 5.0")]
    #[case::negative_amount("deposit, 1, 1, -5.0")]
    #[case::zero_amount("withdrawal, 1, 1, 0")]
    #[case::unquoted_thousands_separator("deposit, 1, 1, 1,000.00")]
    #[case::trailing_comma_after_amount("deposit, 1, 1, 1.0,")]
    #[case::extra_column("deposit, 1, 1, 1.0, note")]
    #[case::dispute_with_two_trailing_commas("dispute, 1, 1,,")]
    fn rejects_invalid_rows(#[case] row: &str) {
        let result = parse_rows(&[row]);
        assert!(result.is_err(), "expected error, got {result:?}");
    }

    /// Without this check `1,000.00` would read as an amount of 1 plus an
    /// ignored column: a valid-looking but wrong deposit.
    #[test]
    fn extra_fields_are_rejected_not_ignored() {
        let rows: Vec<_> = read_transactions(
            format!("{HEADER_ROW}\ndeposit, 1, 1, 1,000.00\ndispute, 1, 1,\n").as_bytes(),
        )
        .collect();

        assert!(
            matches!(
                rows[0],
                Err(ParseError::TooManyFields { line: 2, found: 5 })
            ),
            "got {:?}",
            rows[0]
        );
        // One trailing comma on a dispute is just its empty amount column.
        assert_eq!(rows[1].as_ref().ok(), Some(&dispute(1, 1)));
    }

    #[test]
    fn keeps_reading_after_a_bad_row() {
        let input = format!("{HEADER_ROW}\ndeposit, x, 1, 1.0\ndeposit, 1, 2, 1.0\n");
        let rows: Vec<_> = read_transactions(input.as_bytes()).collect();

        assert_eq!(rows.len(), 2);
        assert!(rows[0].is_err(), "bad row should be an error");
        assert_eq!(rows[1].as_ref().ok(), Some(&deposit(1, 2, dec!(1.0))));
    }

    #[test]
    fn malformed_field_is_a_csv_error() {
        let result = parse_rows(&["deposit, x, 1, 1.0"]);
        assert!(matches!(result, Err(ParseError::Csv(_))), "{result:?}");
    }

    #[test]
    fn stray_quote_only_affects_its_own_row() {
        let rows = read_transactions(
            format!("{HEADER_ROW}\ndeposit,1,1,\"5\ndeposit,1,2,10\ndeposit,2,3,7\n").as_bytes(),
        )
        .collect::<Vec<_>>();
        assert_eq!(rows.len(), 3);
        assert!(rows[0].is_err());
        assert_eq!(rows[1].as_ref().ok(), Some(&deposit(1, 2, dec!(10))));
        assert_eq!(rows[2].as_ref().ok(), Some(&deposit(2, 3, dec!(7))));
    }

    #[test]
    fn rule_violation_reports_its_line() {
        // Header is line 1, so the bad row is line 3.
        let result = parse_rows(&["deposit, 1, 1, 1.0", "deposit, 1, 2,"]);
        assert!(
            matches!(
                result,
                Err(ParseError::Invalid {
                    line: 3,
                    err: TransactionError::MissingAmount
                })
            ),
            "{result:?}"
        );
    }
}
