//! A toy payments engine: reads transactions from CSV, applies deposits,
//! withdrawals and disputes to client accounts, and writes the final balances
//! as CSV.
//!
//! Reading order, following a row through the program:
//!
//! 1. [`pipeline`]: [`run`] and [`process`], the loop that drives the rest.
//! 2. [`input_parser`] and [`transaction`]: CSV rows to [`Transaction`]s.
//! 3. [`engine`]: applies each transaction, tracking disputable deposits.
//! 4. [`transaction_state`]: the dispute lifecycle of a deposit.
//! 5. [`account`]: balances and the rules every change follows.
//! 6. [`output_writer`]: accounts back to CSV.
//!
//! [`Transaction`]: transaction::Transaction

pub mod account;
pub mod engine;
pub mod ids;
pub mod input_parser;
pub mod output_writer;
pub mod pipeline;
pub mod summary;
pub mod transaction;
pub mod transaction_state;

pub use pipeline::{process, run};
pub use summary::Summary;
