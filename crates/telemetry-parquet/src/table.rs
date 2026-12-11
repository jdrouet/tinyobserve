//! Column buffers: rows in, parquet column writers out.

use parquet::{
    column::writer::{ColumnWriter, get_typed_column_writer_mut},
    data_type::{ByteArray, ByteArrayType, DataType, DoubleType, Int32Type, Int64Type},
};
use prost::Message;

use crate::Error;
use crate::rows::{LogRow, MetricRow};

/// Values and levels of one column for the buffered rows.
pub struct Col<T> {
    values: Vec<T>,
    def: Vec<i16>,
    rep: Vec<i16>,
}

impl<T> Default for Col<T> {
    fn default() -> Self {
        Self {
            values: Vec::new(),
            def: Vec::new(),
            rep: Vec::new(),
        }
    }
}

impl<T> Col<T> {
    fn set(&mut self, value: T) {
        self.values.push(value);
    }

    fn opt(&mut self, value: Option<T>) {
        self.def.push(i16::from(value.is_some()));
        self.values.extend(value);
    }

    fn list(&mut self, values: impl IntoIterator<Item = T>) {
        let before = self.values.len();
        self.values.extend(values);
        let n = self.values.len() - before;
        self.rep.push(0);
        if n == 0 {
            self.def.push(0);
        } else {
            self.def.extend(std::iter::repeat_n(1, n));
            self.rep.extend(std::iter::repeat_n(1, n - 1));
        }
    }

    fn write<D: DataType<T = T>>(&mut self, writer: &mut ColumnWriter<'_>) -> Result<(), Error> {
        let def = (!self.def.is_empty()).then_some(self.def.as_slice());
        let rep = (!self.rep.is_empty()).then_some(self.rep.as_slice());
        get_typed_column_writer_mut::<D>(writer).write_batch(&self.values, def, rep)?;
        self.values.clear();
        self.def.clear();
        self.rep.clear();
        Ok(())
    }
}

/// One signal's schema and the buffer that turns its rows into columns.
pub trait Table: Default + Send + 'static {
    type Row: Message + Default + Send + 'static;
    const SCHEMA: &'static str;
    /// Integer columns stored delta-encoded.
    const DELTA: &'static [&'static str];
    /// Float columns stored byte-stream-split.
    const SPLIT: &'static [&'static str];
    fn push(&mut self, row: Self::Row);
    /// Encodes the buffered rows into the writers, in schema order, and empties the buffer.
    fn write(&mut self, w: &mut [ColumnWriter<'static>]) -> Result<(), Error>;
}

fn bytes(value: String) -> ByteArray {
    value.into_bytes().into()
}

#[derive(Default)]
pub struct MetricTable {
    name: Col<ByteArray>,
    unit: Col<ByteArray>,
    series: Col<i64>,
    time: Col<i64>,
    start_time: Col<i64>,
    flags: Col<i32>,
    kind: Col<i32>,
    temporality: Col<i32>,
    monotonic: Col<i32>,
    int_value: Col<i64>,
    real_value: Col<f64>,
    h_count: Col<i64>,
    h_sum: Col<f64>,
    h_min: Col<f64>,
    h_max: Col<f64>,
    h_counts: Col<i64>,
    h_bounds: Col<f64>,
    summary: Col<ByteArray>,
    resource_attributes: Col<ByteArray>,
    attributes: Col<ByteArray>,
}

// Flags and OTLP counts are stored as signed integers and keep their bits.
#[allow(clippy::cast_possible_wrap)]
impl Table for MetricTable {
    type Row = MetricRow;
    const SCHEMA: &'static str = "message point {
        required binary name (STRING);
        required binary unit (STRING);
        required int64 series;
        required int64 time;
        required int64 start_time;
        required int32 flags;
        required int32 kind;
        required int32 temporality;
        required int32 monotonic;
        optional int64 int_value;
        optional double real_value;
        optional int64 h_count;
        optional double h_sum;
        optional double h_min;
        optional double h_max;
        repeated int64 h_counts;
        repeated double h_bounds;
        optional binary summary;
        required binary resource_attributes;
        required binary attributes;
    }";
    const DELTA: &'static [&'static str] = &["series", "time", "start_time", "int_value"];
    const SPLIT: &'static [&'static str] = &["real_value"];

    fn push(&mut self, row: MetricRow) {
        self.name.set(bytes(row.name));
        self.unit.set(bytes(row.unit));
        self.series.set(row.series);
        self.time.set(row.time);
        self.start_time.set(row.start_time);
        self.flags.set(row.flags as i32);
        self.kind.set(row.kind);
        self.temporality.set(row.temporality);
        self.monotonic.set(i32::from(row.monotonic));
        self.int_value.opt(row.int_value);
        self.real_value.opt(row.real_value);
        self.h_count.opt(row.h_count.map(|v| v as i64));
        self.h_sum.opt(row.h_sum);
        self.h_min.opt(row.h_min);
        self.h_max.opt(row.h_max);
        self.h_counts
            .list(row.h_counts.into_iter().map(|v| v as i64));
        self.h_bounds.list(row.h_bounds);
        self.summary.opt(row.summary.map(Into::into));
        self.resource_attributes.set(row.resource_attributes.into());
        self.attributes.set(row.attributes.into());
    }

    fn write(&mut self, w: &mut [ColumnWriter<'static>]) -> Result<(), Error> {
        self.name.write::<ByteArrayType>(&mut w[0])?;
        self.unit.write::<ByteArrayType>(&mut w[1])?;
        self.series.write::<Int64Type>(&mut w[2])?;
        self.time.write::<Int64Type>(&mut w[3])?;
        self.start_time.write::<Int64Type>(&mut w[4])?;
        self.flags.write::<Int32Type>(&mut w[5])?;
        self.kind.write::<Int32Type>(&mut w[6])?;
        self.temporality.write::<Int32Type>(&mut w[7])?;
        self.monotonic.write::<Int32Type>(&mut w[8])?;
        self.int_value.write::<Int64Type>(&mut w[9])?;
        self.real_value.write::<DoubleType>(&mut w[10])?;
        self.h_count.write::<Int64Type>(&mut w[11])?;
        self.h_sum.write::<DoubleType>(&mut w[12])?;
        self.h_min.write::<DoubleType>(&mut w[13])?;
        self.h_max.write::<DoubleType>(&mut w[14])?;
        self.h_counts.write::<Int64Type>(&mut w[15])?;
        self.h_bounds.write::<DoubleType>(&mut w[16])?;
        self.summary.write::<ByteArrayType>(&mut w[17])?;
        self.resource_attributes
            .write::<ByteArrayType>(&mut w[18])?;
        self.attributes.write::<ByteArrayType>(&mut w[19])?;
        Ok(())
    }
}

#[derive(Default)]
pub struct LogTable {
    time: Col<i64>,
    observed: Col<i64>,
    severity_number: Col<i32>,
    severity_text: Col<ByteArray>,
    scope_name: Col<ByteArray>,
    scope_version: Col<ByteArray>,
    body: Col<ByteArray>,
    attributes: Col<ByteArray>,
    resource_attributes: Col<ByteArray>,
    trace_id: Col<ByteArray>,
    span_id: Col<ByteArray>,
    flags: Col<i32>,
}

#[allow(clippy::cast_possible_wrap)]
impl Table for LogTable {
    type Row = LogRow;
    const SCHEMA: &'static str = "message log {
        required int64 time;
        required int64 observed;
        required int32 severity_number;
        required binary severity_text (STRING);
        required binary scope_name (STRING);
        required binary scope_version (STRING);
        optional binary body;
        required binary attributes;
        required binary resource_attributes;
        required binary trace_id;
        required binary span_id;
        required int32 flags;
    }";
    const DELTA: &'static [&'static str] = &["time", "observed"];
    const SPLIT: &'static [&'static str] = &[];

    fn push(&mut self, row: LogRow) {
        self.time.set(row.time);
        self.observed.set(row.observed);
        self.severity_number.set(row.severity_number);
        self.severity_text.set(bytes(row.severity_text));
        self.scope_name.set(bytes(row.scope_name));
        self.scope_version.set(bytes(row.scope_version));
        self.body.opt(row.body.map(Into::into));
        self.attributes.set(row.attributes.into());
        self.resource_attributes.set(row.resource_attributes.into());
        self.trace_id.set(row.trace_id.into());
        self.span_id.set(row.span_id.into());
        self.flags.set(row.flags as i32);
    }

    fn write(&mut self, w: &mut [ColumnWriter<'static>]) -> Result<(), Error> {
        self.time.write::<Int64Type>(&mut w[0])?;
        self.observed.write::<Int64Type>(&mut w[1])?;
        self.severity_number.write::<Int32Type>(&mut w[2])?;
        self.severity_text.write::<ByteArrayType>(&mut w[3])?;
        self.scope_name.write::<ByteArrayType>(&mut w[4])?;
        self.scope_version.write::<ByteArrayType>(&mut w[5])?;
        self.body.write::<ByteArrayType>(&mut w[6])?;
        self.attributes.write::<ByteArrayType>(&mut w[7])?;
        self.resource_attributes.write::<ByteArrayType>(&mut w[8])?;
        self.trace_id.write::<ByteArrayType>(&mut w[9])?;
        self.span_id.write::<ByteArrayType>(&mut w[10])?;
        self.flags.write::<Int32Type>(&mut w[11])?;
        Ok(())
    }
}
