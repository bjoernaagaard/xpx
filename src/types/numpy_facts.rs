//! Dtype, rank, shape, value range and purity of `NumPy` expressions.
//!
//! This is a narrow `NumPy` refinement on top of `ty`, not general type inference. `ty` answers
//! dtype and rank questions where annotations or typed signatures do. It infers `Any` for most
//! array arithmetic, and it has no notion of a literal shape or a value range, so this module
//! follows constructors and operators for those.

use std::cell::RefCell;

use ruff_python_ast as ast;
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::FxHashMap;

use crate::types::facts::{DisturbanceKind, FileFacts, ObjectLibrary};
use crate::types::provider::{ProbeId, TypeProvider};

const MAX_EXPRESSION_DEPTH: usize = 24;

/// Largest magnitude tracked as finite. Every `NumPy` real dtype down to `float16` holds it.
const MAX_TRACKED_VALUE: f64 = 32_768.0;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ArrayDtype {
    #[default]
    Unknown,
    RealFloat,
    Int,
    Bool,
    Complex,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    #[default]
    Unknown,
    /// An `ndarray` with one or more dimensions, or of unknown rank.
    Array,
    /// A Python number or a `NumPy` scalar.
    Scalar,
    /// A Python list or tuple.
    Sequence,
}

/// Closed range that contains every element. `low` keeps the sign of a zero.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ValueRange {
    low: f64,
    high: f64,
}

impl ValueRange {
    /// Widens the bounds so that they hold after rounding to any dtype from `float16` up. Without
    /// this, `np.float32(0.7) - 0.7` would count as zero although it is negative.
    fn new(low: f64, high: f64) -> Option<Self> {
        const RELATIVE: f64 = 1.0 / 1024.0;
        const SUBNORMAL: f64 = 1e-7;
        let low = if low.is_sign_positive() {
            (low - low * RELATIVE - SUBNORMAL).max(0.0)
        } else {
            low + low * RELATIVE - SUBNORMAL
        };
        let high = high + high.abs() * RELATIVE + SUBNORMAL;
        (low >= -MAX_TRACKED_VALUE && high <= MAX_TRACKED_VALUE).then_some(Self { low, high })
    }

    /// Whether no element is negative or a negative zero.
    fn is_sign_positive(self) -> bool {
        self.low.is_sign_positive()
    }

    fn combine(self, other: Self, op: ast::Operator) -> Option<Self> {
        match op {
            ast::Operator::Add => Self::new(self.low + other.low, self.high + other.high),
            ast::Operator::Sub => self.combine(other.negate(), ast::Operator::Add),
            ast::Operator::Mult if self.is_sign_positive() && other.is_sign_positive() => {
                Self::new(self.low * other.low, self.high * other.high)
            }
            ast::Operator::Mult => {
                let bound = self.magnitude() * other.magnitude();
                Self::new(-bound, bound)
            }
            _ => None,
        }
    }

    fn negate(self) -> Self {
        Self {
            low: -self.high,
            high: -self.low,
        }
    }

    fn magnitude(self) -> f64 {
        self.low.abs().max(self.high.abs())
    }

    fn cover(self, other: Self) -> Self {
        let low = if other.low < self.low || other.low.is_sign_negative() && self.low == 0.0 {
            other.low
        } else {
            self.low
        };
        Self {
            low,
            high: self.high.max(other.high),
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Layout {
    RowMajor,
    #[default]
    Unknown,
}

/// What is known about the value of one expression. Every unknown property stays `None` or
/// `Unknown`, and nothing here is a guess.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ArrayFacts {
    pub kind: ValueKind,
    pub dtype: ArrayDtype,
    /// `RealFloat` also includes float16, float32 and extended precision.
    pub float64: bool,
    /// Known rank. Implied by `shape` when that is known.
    pub ndim: Option<usize>,
    /// Length of each dimension, where `None` is an unknown length.
    pub shape: Option<Vec<Option<u64>>>,
    /// Evaluating the expression has no side effects, so it can be repeated or reordered.
    pub pure: bool,
    layout: Layout,
    range: Option<ValueRange>,
}

impl ArrayFacts {
    fn unknown(pure: bool) -> Self {
        Self {
            pure,
            ..Self::default()
        }
    }

    fn scalar(dtype: ArrayDtype, range: Option<ValueRange>) -> Self {
        Self {
            kind: ValueKind::Scalar,
            dtype,
            float64: false,
            ndim: Some(0),
            shape: Some(Vec::new()),
            pure: true,
            layout: Layout::RowMajor,
            range,
        }
    }

    fn array(dtype: ArrayDtype, shape: Option<Vec<Option<u64>>>) -> Self {
        Self {
            kind: ValueKind::Array,
            dtype,
            float64: false,
            ndim: shape.as_ref().map(Vec::len),
            shape,
            pure: true,
            layout: Layout::Unknown,
            range: None,
        }
    }

    fn with_range(mut self, range: Option<ValueRange>) -> Self {
        // A small integer dtype wraps around, so ranges are tracked for floats and literals only.
        if self.dtype == ArrayDtype::RealFloat || self.kind != ValueKind::Array {
            self.range = range;
        }
        self
    }

    fn with_float64(mut self, proven: bool) -> Self {
        self.float64 = self.dtype == ArrayDtype::RealFloat && proven;
        self
    }

    /// Whether this is proven to be a real floating-point array of the given rank.
    pub fn is_real_float_array(&self, ndim: usize) -> bool {
        self.kind == ValueKind::Array
            && self.dtype == ArrayDtype::RealFloat
            && self.ndim == Some(ndim)
    }

    /// Whether every element is proven finite.
    pub fn is_finite(&self) -> bool {
        self.range.is_some()
    }
}

/// Position of `np.diag(v)` in a product with a matrix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagonalSide {
    /// `np.diag(v) @ a`, which scales rows.
    Left,
    /// `a @ np.diag(v)`, which scales columns.
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeCompatibility {
    /// The product is defined, and broadcasting multiplies the same pairs.
    Compatible,
    /// The product raises, although broadcasting may still succeed.
    Incompatible,
    Unknown,
}

/// Evidence for replacing `a @ np.diag(v)` with `a * v`, or `np.diag(v) @ a` with
/// `v[:, None] * a`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagonalRewriteEvidence {
    /// A pure 2-D and a pure 1-D real float array: the fact predicate of `numpy/matmul-diagonal`.
    /// It assumes that nobody reshapes them in place through another reference. The other fields
    /// do not: any such reference ends `finite`.
    pub operands_match: bool,
    pub shape: ShapeCompatibility,
    // Matmul returns a C-order result. Elementwise multiplication can preserve
    // a transposed input's layout, observable via strides or ravel("K").
    matrix_layout: Layout,
    /// Every element of both operands is finite.
    pub finite: bool,
    /// No element of either operand is negative or a negative zero.
    pub sign_positive: bool,
}

impl DiagonalRewriteEvidence {
    /// Whether the rewrite returns the same array for every possible input.
    ///
    /// The product also adds zeros times the other elements. For an infinite or NaN element these
    /// add NaN, and they turn a negative zero into a positive zero. For a length mismatch the
    /// product raises, while `(m, 1) * (n,)` broadcasts to a new shape.
    pub fn is_value_preserving(self) -> bool {
        self.operands_match
            && self.shape == ShapeCompatibility::Compatible
            && self.matrix_layout == Layout::RowMajor
            && self.finite
            && self.sign_positive
    }
}

/// Collects the evidence for one product of `matrix` with `np.diag(vector)`.
pub fn diagonal_product_evidence<'ast>(
    facts: &FileFacts<'_, '_, 'ast>,
    matrix: &'ast ast::Expr,
    vector: &'ast ast::Expr,
    side: DiagonalSide,
) -> DiagonalRewriteEvidence {
    let matrix = array_facts(facts, matrix);
    let vector = array_facts(facts, vector);
    let inner = matrix.shape.as_ref().and_then(|shape| match side {
        DiagonalSide::Left => *shape.first()?,
        DiagonalSide::Right => *shape.last()?,
    });
    let length = vector.shape.as_ref().and_then(|shape| *shape.first()?);
    DiagonalRewriteEvidence {
        operands_match: matrix.is_real_float_array(2)
            && vector.is_real_float_array(1)
            && matrix.pure
            && vector.pure,
        shape: match (inner, length) {
            (Some(inner), Some(length)) if inner == length => ShapeCompatibility::Compatible,
            (Some(_), Some(_)) => ShapeCompatibility::Incompatible,
            _ => ShapeCompatibility::Unknown,
        },
        matrix_layout: matrix.layout,
        finite: matrix.is_finite() && vector.is_finite(),
        sign_positive: [&matrix, &vector]
            .iter()
            .all(|facts| facts.range.is_some_and(ValueRange::is_sign_positive)),
    }
}

/// Small, fresh float64 arrays of zeros and ones. All sums, squares and
/// pairwise products in the rewrite rules are exact for these dimensions.
/// A dtype, shape or finiteness proof alone cannot rule out rounding changes.
pub(crate) fn small_binary_array<'ast>(
    facts: &FileFacts<'_, '_, 'ast>,
    name: &'ast ast::ExprName,
    value: &'ast ast::Expr,
    use_site: TextRange,
) -> Option<Vec<u64>> {
    let definitions = facts.local_definitions(name)?;
    let [definition] = definitions.as_slice() else {
        return None;
    };
    let call = value.as_call_expr()?;
    if facts.definition_value(*definition)?.range() != value.range()
        || facts
            .disturbance_between(
                name,
                ObjectLibrary::Numpy,
                value.range(),
                TextRange::empty(use_site.start()),
            )
            .is_some()
        || !matches!(
            facts
                .provider()
                .library_member(&call.func, "numpy")?
                .as_str(),
            "ones" | "zeros" | "eye" | "identity"
        )
    {
        return None;
    }
    let array = array_facts(facts, value);
    if !array.float64 || !array.pure || array.layout != Layout::RowMajor || !array.is_finite() {
        return None;
    }
    let shape: Vec<u64> = array.shape?.into_iter().collect::<Option<_>>()?;
    (matches!(shape.len(), 1 | 2) && shape.iter().all(|n| (1..=32).contains(n))).then_some(shape)
}

/// Computes what is provable about `expr`.
pub fn array_facts<'ast>(facts: &FileFacts<'_, '_, 'ast>, expr: &'ast ast::Expr) -> ArrayFacts {
    ArrayEvaluator {
        facts,
        evaluated: RefCell::default(),
    }
    .evaluate(expr, 0)
}

struct ArrayEvaluator<'f, 'a, 'db, 'ast> {
    facts: &'f FileFacts<'a, 'db, 'ast>,
    /// Results by source range. Without it, `b = a * a; c = b * b; ...` doubles the work per line.
    evaluated: RefCell<FxHashMap<TextRange, ArrayFacts>>,
}

impl<'ast> ArrayEvaluator<'_, '_, '_, 'ast> {
    fn evaluate(&self, expr: &'ast ast::Expr, depth: usize) -> ArrayFacts {
        if let Some(known) = self.evaluated.borrow().get(&expr.range()) {
            return known.clone();
        }
        if depth >= MAX_EXPRESSION_DEPTH {
            return ArrayFacts::unknown(false);
        }
        let facts = self.evaluate_uncached(expr, depth + 1);
        self.evaluated
            .borrow_mut()
            .insert(expr.range(), facts.clone());
        facts
    }

    fn evaluate_uncached(&self, expr: &'ast ast::Expr, depth: usize) -> ArrayFacts {
        let refined = match expr {
            ast::Expr::NumberLiteral(number) => number_facts(&number.value),
            ast::Expr::BooleanLiteral(literal) => {
                let value = f64::from(u8::from(literal.value));
                ArrayFacts::scalar(ArrayDtype::Bool, ValueRange::new(value, value))
            }
            ast::Expr::List(ast::ExprList { elts, .. })
            | ast::Expr::Tuple(ast::ExprTuple { elts, .. }) => self.sequence(elts, depth),
            ast::Expr::Name(name) => self.name(name, depth),
            ast::Expr::Call(call) => self.call(call, depth),
            ast::Expr::UnaryOp(unary) => self.unary(unary, depth),
            ast::Expr::BinOp(binary) => {
                let left = self.evaluate(&binary.left, depth);
                let right = self.evaluate(&binary.right, depth);
                Self::binary(binary, &left, &right)
            }
            ast::Expr::Compare(compare) => self.compare(compare, depth),
            ast::Expr::Attribute(attr) => self.attribute(attr, depth),
            ast::Expr::Subscript(subscript) => self.subscript(subscript, depth),
            _ => ArrayFacts::unknown(false),
        };
        self.with_inferred_type(expr, refined)
    }

    /// Fills properties that the expression walk left open from the type that `ty` infers.
    fn with_inferred_type(&self, expr: &'ast ast::Expr, mut facts: ArrayFacts) -> ArrayFacts {
        let is_open = facts.kind == ValueKind::Unknown
            || (facts.kind == ValueKind::Array
                && (facts.dtype == ArrayDtype::Unknown || facts.ndim.is_none()));
        if !is_open {
            return facts;
        }
        if let ast::Expr::Name(name) = expr
            && self.facts.may_be_reshaped(name)
        {
            // The inferred type describes the array before `a.shape = ...` or `a.resize(...)`.
            return facts;
        }
        let provider = self.facts.provider();
        let matches = |probes: &[ProbeId]| {
            probes
                .iter()
                .any(|&probe| provider.matches_probe(expr, probe).matched)
        };
        let (kind, dtype) = if matches(&[
            ProbeId::NumpyNdarrayFloat64,
            ProbeId::NumpyNdarrayFloat32,
            ProbeId::NumpyNdarrayFloat16,
        ]) {
            (ValueKind::Array, ArrayDtype::RealFloat)
        } else if matches(&[ProbeId::NumpyNdarrayInt64, ProbeId::NumpyNdarrayInt32]) {
            (ValueKind::Array, ArrayDtype::Int)
        } else if matches(&[ProbeId::NumpyNdarrayBool]) {
            (ValueKind::Array, ArrayDtype::Bool)
        } else if matches(&[
            ProbeId::NumpyFloat64,
            ProbeId::NumpyFloat32,
            ProbeId::NumpyFloat16,
        ]) {
            (ValueKind::Scalar, ArrayDtype::RealFloat)
        } else if matches(&[ProbeId::NumpyInt64, ProbeId::NumpyInt32]) {
            (ValueKind::Scalar, ArrayDtype::Int)
        } else if matches(&[ProbeId::NumpyBool]) {
            (ValueKind::Scalar, ArrayDtype::Bool)
        } else {
            (ValueKind::Unknown, ArrayDtype::Unknown)
        };
        // `np.matrix` is an `ndarray` with a different `*`, so subclasses do not count as arrays.
        let is_plain_array = || {
            let (classes, _) = provider.nominal_fqns(expr);
            classes.iter().all(|class| class.name == "ndarray")
        };
        if kind == ValueKind::Array && !is_plain_array() {
            return facts;
        }
        if facts.kind == ValueKind::Unknown
            && kind == ValueKind::Unknown
            && self.facts.nominal_instance(expr, "builtins", "int")
        {
            // Used for arithmetic and range bounds only. An int annotation can
            // include bool and does not by itself prove a scalar array index.
            return ArrayFacts {
                pure: facts.pure,
                ..ArrayFacts::scalar(ArrayDtype::Int, None)
            };
        }
        if facts.kind == ValueKind::Unknown {
            facts.kind = kind;
        }
        if facts.kind == kind && facts.dtype == ArrayDtype::Unknown {
            facts.dtype = dtype;
            facts.float64 = dtype == ArrayDtype::RealFloat
                && matches(&[ProbeId::NumpyNdarrayFloat64, ProbeId::NumpyFloat64]);
        }
        if facts.kind == ValueKind::Array && facts.ndim.is_none() {
            facts.ndim = if matches(&[ProbeId::NumpyNdarray1d]) {
                Some(1)
            } else if matches(&[ProbeId::NumpyNdarray2d]) {
                Some(2)
            } else {
                None
            };
        }
        facts
    }

    /// Follows a name to its one local assignment. A read has no side effects.
    fn name(&self, name: &'ast ast::ExprName, depth: usize) -> ArrayFacts {
        let unknown = ArrayFacts::unknown(true);
        let Some(definitions) = self.facts.local_definitions(name) else {
            return unknown;
        };
        let [definition] = definitions.as_slice() else {
            return unknown;
        };
        let Some(value) = self.facts.definition_value(*definition) else {
            return unknown;
        };
        let mut facts = self.evaluate(value, depth);
        facts.pure = true;
        match self.facts.disturbance_between(
            name,
            ObjectLibrary::Numpy,
            value.range(),
            name.range(),
        ) {
            None => facts,
            Some(DisturbanceKind::SequenceAlias) if facts.kind != ValueKind::Sequence => facts,
            Some(DisturbanceKind::DiagonalView) if facts.ndim == Some(1) => facts,
            Some(DisturbanceKind::Reshaped) => unknown,
            // Writes into an array change its values, but not its dtype or shape.
            Some(_) if facts.kind == ValueKind::Array => {
                facts.range = None;
                facts
            }
            Some(_) => unknown,
        }
    }

    fn sequence(&self, elements: &'ast [ast::Expr], depth: usize) -> ArrayFacts {
        let mut combined: Option<ArrayFacts> = None;
        let mut pure = true;
        let mut understood = !elements.is_empty();
        for element in elements {
            let facts = self.evaluate(element, depth);
            pure &= facts.pure;
            understood &= matches!(facts.kind, ValueKind::Scalar | ValueKind::Sequence)
                && facts.shape.is_some();
            combined = Some(match combined {
                None => facts,
                Some(mut all) => {
                    understood &= all.shape == facts.shape;
                    let dtype = promote(all.dtype, facts.dtype);
                    all.float64 =
                        dtype == ArrayDtype::RealFloat && promotes_to_float64(&all, &facts);
                    all.dtype = dtype;
                    all.range = all.range.zip(facts.range).map(|(a, b)| a.cover(b));
                    all
                }
            });
        }
        let mut result = ArrayFacts {
            kind: ValueKind::Sequence,
            pure,
            ..ArrayFacts::default()
        };
        if let Some(inner) = combined.filter(|_| understood) {
            let mut shape = vec![u64::try_from(elements.len()).ok()];
            shape.extend(inner.shape.unwrap_or_default());
            result.ndim = Some(shape.len());
            result.shape = Some(shape);
            result.dtype = inner.dtype;
            result.float64 = inner.float64;
            result.range = inner.range;
        }
        result
    }

    fn unary(&self, unary: &'ast ast::ExprUnaryOp, depth: usize) -> ArrayFacts {
        let mut facts = self.evaluate(&unary.operand, depth);
        if !matches!(facts.kind, ValueKind::Array | ValueKind::Scalar) {
            return ArrayFacts::unknown(false);
        }
        match (unary.op, facts.dtype) {
            (_, ArrayDtype::Unknown) | (ast::UnaryOp::Not, _) => {
                return ArrayFacts::unknown(false);
            }
            (ast::UnaryOp::UAdd, _) => {}
            (ast::UnaryOp::USub, ArrayDtype::Bool) => return ArrayFacts::unknown(false),
            // The integer literal `-0` has no sign.
            (ast::UnaryOp::USub, ArrayDtype::Int) => {
                facts.range = facts.range.map(|range| ValueRange {
                    low: 0.0 - range.high,
                    high: 0.0 - range.low,
                });
            }
            (ast::UnaryOp::USub, _) => facts.range = facts.range.map(ValueRange::negate),
            (ast::UnaryOp::Invert, ArrayDtype::Int | ArrayDtype::Bool) => facts.range = None,
            (ast::UnaryOp::Invert, _) => return ArrayFacts::unknown(false),
        }
        facts
    }

    fn compare(&self, compare: &'ast ast::ExprCompare, depth: usize) -> ArrayFacts {
        let ([op], [left, right]) = (&*compare.ops, &*compare.operands) else {
            return ArrayFacts::unknown(false);
        };
        let is_elementwise = !matches!(
            op,
            ast::CmpOp::Is | ast::CmpOp::IsNot | ast::CmpOp::In | ast::CmpOp::NotIn
        );
        let mut left_facts = self.evaluate(left, depth);
        // Even a bare ndarray has elementwise comparisons against numeric scalars.
        if left_facts.kind == ValueKind::Unknown
            && right.is_number_literal_expr()
            && self.facts.nominal_instance(left, "numpy", "ndarray")
            && !self.facts.provider().is_shadowed("numpy")
            && is_elementwise
        {
            left_facts.kind = ValueKind::Array;
            left_facts.dtype = ArrayDtype::Bool;
            return left_facts;
        }
        let left = left_facts;
        let right = self.evaluate(right, depth);
        if !is_elementwise || !is_numeric(&left) || !is_numeric(&right) {
            return ArrayFacts::unknown(false);
        }
        broadcast(ArrayDtype::Bool, &left, &right)
    }

    fn binary(binary: &ast::ExprBinOp, left: &ArrayFacts, right: &ArrayFacts) -> ArrayFacts {
        if !is_numeric(left) || !is_numeric(right) {
            // Unknown operands can run arbitrary operator overloads.
            return ArrayFacts::unknown(false);
        }
        if binary.op == ast::Operator::MatMult {
            return matrix_product(left, right);
        }
        let promoted = promote(left.dtype, right.dtype);
        let dtype = match binary.op {
            ast::Operator::Add | ast::Operator::Mult => promoted,
            ast::Operator::Sub if promoted != ArrayDtype::Bool => promoted,
            ast::Operator::Div
                if matches!(
                    promoted,
                    ArrayDtype::RealFloat | ArrayDtype::Int | ArrayDtype::Bool
                ) =>
            {
                ArrayDtype::RealFloat
            }
            ast::Operator::Div if promoted == ArrayDtype::Complex => promoted,
            // A Python `int ** -1` is a float, so integer powers stay unknown.
            ast::Operator::Pow
                if matches!(promoted, ArrayDtype::RealFloat | ArrayDtype::Complex) =>
            {
                promoted
            }
            ast::Operator::FloorDiv | ast::Operator::Mod
                if matches!(promoted, ArrayDtype::RealFloat | ArrayDtype::Int) =>
            {
                promoted
            }
            ast::Operator::BitAnd | ast::Operator::BitOr | ast::Operator::BitXor
                if matches!(promoted, ArrayDtype::Int | ArrayDtype::Bool) =>
            {
                promoted
            }
            _ => ArrayDtype::Unknown,
        };
        if left.kind == ValueKind::Scalar && right.kind == ValueKind::Scalar {
            // Python scalar arithmetic can overflow or raise, so its range stays unknown. A negative
            // float to a fractional power is complex.
            return if dtype == ArrayDtype::Unknown || binary.op == ast::Operator::Pow {
                ArrayFacts::unknown(false)
            } else {
                ArrayFacts {
                    pure: left.pure && right.pure,
                    ..ArrayFacts::scalar(dtype, None).with_float64(promotes_to_float64(left, right))
                }
            };
        }
        let range = match (left.range, right.range) {
            (Some(base), _) if binary.op == ast::Operator::Pow => small_exponent(&binary.right)
                .and_then(|exponent| {
                    let one = ValueRange {
                        low: 1.0,
                        high: 1.0,
                    };
                    (0..exponent).try_fold(one, |power, _| power.combine(base, ast::Operator::Mult))
                }),
            (Some(left), Some(right)) => left.combine(right, binary.op),
            _ => None,
        };
        broadcast(dtype, left, right).with_range(range)
    }

    fn attribute(&self, attr: &'ast ast::ExprAttribute, depth: usize) -> ArrayFacts {
        let base = self.evaluate(&attr.value, depth);
        if base.kind != ValueKind::Array {
            return ArrayFacts::unknown(false);
        }
        match attr.attr.as_str() {
            "T" => ArrayFacts {
                layout: Layout::Unknown,
                shape: base.shape.map(|mut shape| {
                    shape.reverse();
                    shape
                }),
                ..base
            },
            "ndim" | "size" => ArrayFacts {
                pure: base.pure,
                ..ArrayFacts::scalar(ArrayDtype::Int, None)
            },
            "shape" => ArrayFacts {
                kind: ValueKind::Sequence,
                pure: base.pure,
                ..ArrayFacts::default()
            },
            _ => ArrayFacts::unknown(false),
        }
    }

    /// Applies integer, slice and `None` indices, which select elements without computing any.
    fn subscript(&self, subscript: &'ast ast::ExprSubscript, depth: usize) -> ArrayFacts {
        let base = self.evaluate(&subscript.value, depth);
        if base.kind == ValueKind::Sequence
            && subscript
                .value
                .as_attribute_expr()
                .is_some_and(|attr| attr.attr.as_str() == "shape")
            && self.is_integer(&subscript.slice, depth)
        {
            return ArrayFacts {
                pure: base.pure,
                ..ArrayFacts::scalar(ArrayDtype::Int, None)
            };
        }
        // A builtin int conversion gives an integer index, unlike an int
        // annotation (which admits bool). Only refine the scalar result here.
        if base.kind == ValueKind::Array
            && base.ndim == Some(1)
            && let Some(call) = crate::types::unique_reaching_call(self.facts, &subscript.slice)
            && let ast::Expr::Name(func) = &*call.func
            && func.id == "int"
            && self.facts.is_builtin(func)
        {
            return ArrayFacts {
                pure: base.pure && subscript.slice.is_name_expr(),
                ..ArrayFacts::scalar(base.dtype, None).with_float64(base.float64)
            };
        }
        let indices = match subscript.slice.as_ref() {
            ast::Expr::Tuple(tuple) => tuple.elts.as_slice(),
            single => std::slice::from_ref(single),
        };
        let mut pure = base.pure;
        let mut dimensions = base
            .shape
            .clone()
            .or_else(|| base.ndim.map(|n| vec![None; n]));
        let mut kept: Vec<Option<u64>> = Vec::new();
        let mut consumed = 0;
        for index in indices {
            match index {
                ast::Expr::Slice(slice) => {
                    let bounds = [&slice.lower, &slice.upper, &slice.step];
                    pure &= bounds
                        .into_iter()
                        .flatten()
                        .all(|bound| self.evaluate(bound, depth).pure);
                    let is_full = slice.lower.is_none() && slice.upper.is_none();
                    let length = dimensions.as_ref().and_then(|d| *d.get(consumed)?);
                    kept.push(length.filter(|_| is_full && slice.step.is_none()));
                    consumed += 1;
                }
                ast::Expr::NoneLiteral(_) => kept.push(Some(1)),
                _ if self.is_integer(index, depth) => {
                    pure &= self.evaluate(index, depth).pure;
                    consumed += 1;
                }
                _ => dimensions = None,
            }
        }
        if base.kind != ValueKind::Array {
            return ArrayFacts::unknown(false);
        }
        let shape = dimensions
            .filter(|dimensions| consumed <= dimensions.len())
            .map(|dimensions| {
                kept.extend_from_slice(&dimensions[consumed..]);
                kept
            });
        let mut facts = match shape {
            Some(shape) if shape.is_empty() => ArrayFacts::scalar(base.dtype, base.range),
            Some(shape) => ArrayFacts::array(base.dtype, Some(shape)).with_range(base.range),
            None => return ArrayFacts::unknown(false),
        };
        facts.pure = pure;
        facts.float64 = base.float64;
        facts
    }

    fn call(&self, call: &'ast ast::ExprCall, depth: usize) -> ArrayFacts {
        let arguments = &call.arguments;
        if let ast::Expr::Attribute(method) = &*call.func
            && method.attr.as_str() == "astype"
            && arguments.len() == 1
            && let Some(dtype) = arguments.find_argument_value("dtype", 0)
        {
            let source = self.evaluate(&method.value, depth);
            if source.kind == ValueKind::Array
                || (self
                    .facts
                    .nominal_instance(&method.value, "numpy", "ndarray")
                    && !self.facts.provider().is_shadowed("numpy"))
            {
                let (dtype, float64) = self.dtype_argument(dtype);
                return ArrayFacts {
                    pure: false,
                    ndim: source.ndim,
                    ..ArrayFacts::array(dtype, source.shape).with_float64(float64)
                };
            }
        }
        let Some(function) = self
            .facts
            .provider()
            .library_member(&call.func, ObjectLibrary::Numpy.root())
        else {
            return ArrayFacts::unknown(false);
        };
        let Some(signature) = SIGNATURES
            .iter()
            .find(|signature| signature.name == function)
        else {
            return ArrayFacts::unknown(false);
        };
        self.numpy_call(arguments, signature, depth)
    }

    fn numpy_call(
        &self,
        arguments: &'ast ast::Arguments,
        signature: &Signature,
        depth: usize,
    ) -> ArrayFacts {
        let function = signature.name;
        let is_understood = arguments.args.len() <= signature.parameters.len()
            && !arguments.args.iter().any(ast::Expr::is_starred_expr)
            && arguments.keywords.iter().all(|keyword| {
                keyword
                    .arg
                    .as_ref()
                    .is_some_and(|arg| signature.parameters.contains(&arg.as_str()))
            });
        if !is_understood {
            return ArrayFacts::unknown(false);
        }
        let argument = |name: &str| {
            let position = signature.parameters.iter().position(|p| *p == name)?;
            arguments.find_argument_value(name, position)
        };
        let Some(first) = argument(signature.parameters[0]) else {
            return ArrayFacts::unknown(false);
        };
        let dtype = argument("dtype");
        let precision = dtype.map(|dtype| self.dtype_argument(dtype));
        let declared = precision.map(|(kind, _)| kind);
        let mut facts = match signature.family {
            Family::Filled(low, high) => ArrayFacts::array(
                declared.unwrap_or(ArrayDtype::RealFloat),
                self.shape(first, depth),
            )
            .with_range(ValueRange::new(low, high)),
            Family::Uninitialized => ArrayFacts::array(
                declared.unwrap_or(ArrayDtype::RealFloat),
                self.shape(first, depth),
            ),
            Family::Full => {
                let Some(fill) = argument("fill_value") else {
                    return ArrayFacts::unknown(false);
                };
                let fill = self.evaluate(fill, depth);
                let known_fill = (fill.kind == ValueKind::Scalar).then_some(fill.dtype);
                let dtype = declared.or(known_fill).unwrap_or_default();
                let mut facts =
                    ArrayFacts::array(dtype, self.shape(first, depth)).with_range(fill.range);
                facts.pure = fill.pure;
                facts
            }
            Family::Identity => {
                let columns = argument("M")
                    .filter(|m| !m.is_none_literal_expr())
                    .unwrap_or(first);
                if !self.is_integer(first, depth)
                    || !self.is_integer(columns, depth)
                    || argument("k").is_some_and(|k| !self.is_integer(k, depth))
                {
                    return ArrayFacts::unknown(false);
                }
                let rows = self.length(first, depth);
                let columns = self.length(columns, depth);
                ArrayFacts::array(
                    declared.unwrap_or(ArrayDtype::RealFloat),
                    Some(vec![rows, columns]),
                )
                .with_range(ValueRange::new(0.0, 1.0))
            }
            Family::Convert => self.converted(first, declared, depth),
            Family::Linspace => {
                let Some(stop) = argument("stop") else {
                    return ArrayFacts::unknown(false);
                };
                if ![first, stop].into_iter().all(|arg| {
                    arg.as_number_literal_expr()
                        .is_some_and(|n| !matches!(n.value, ast::Number::Complex { .. }))
                }) {
                    return ArrayFacts::unknown(false);
                }
                ArrayFacts::array(
                    ArrayDtype::RealFloat,
                    Some(vec![argument("num").and_then(|n| self.length(n, depth))]),
                )
                .with_float64(true)
            }
            Family::Diagonal => diagonal(&self.evaluate(first, depth)),
            Family::Elementwise => elementwise(&self.evaluate(first, depth), function),
            Family::Reduction => reduction(&self.evaluate(first, depth), function),
        };
        if matches!(
            signature.family,
            Family::Filled(..) | Family::Identity | Family::Full
        ) || (matches!(signature.family, Family::Diagonal) && facts.ndim == Some(2))
        {
            facts.layout = Layout::RowMajor;
        }
        if let Some((_, float64)) = precision {
            facts.float64 = float64;
        } else if matches!(
            signature.family,
            Family::Filled(..) | Family::Uninitialized | Family::Identity
        ) {
            facts.float64 = true;
        }
        // A single int dimension yields a vector if construction succeeds.
        // Do not infer shape or exact values: bool is also an int.
        if facts.ndim.is_none()
            && signature.parameters[0] == "shape"
            && first.is_name_expr()
            && self.facts.nominal_instance(first, "builtins", "int")
        {
            facts.ndim = Some(1);
            facts.range = None;
        }
        facts.pure &= arguments
            .args
            .iter()
            .chain(arguments.keywords.iter().map(|keyword| &keyword.value))
            .all(|value| {
                if dtype.is_some_and(|dtype| std::ptr::eq(value, dtype)) {
                    self.is_pure_dtype(value)
                } else {
                    self.is_pure_argument(value, depth)
                }
            });
        facts
    }

    /// Whether evaluating an argument and handing it to `NumPy` has no side effects. An unknown
    /// object may run code in `__array__` or `__index__`.
    fn is_pure_argument(&self, expr: &'ast ast::Expr, depth: usize) -> bool {
        let facts = self.evaluate(expr, depth);
        match expr {
            ast::Expr::NoneLiteral(_) | ast::Expr::StringLiteral(_) => true,
            _ => facts.pure && (facts.kind != ValueKind::Unknown || self.is_integer(expr, depth)),
        }
    }

    fn is_pure_dtype(&self, expr: &ast::Expr) -> bool {
        let provider = self.facts.provider();
        expr.is_name_expr()
            || expr.is_literal_expr()
            || provider
                .library_member(expr, ObjectLibrary::Numpy.root())
                .is_some()
    }

    /// `np.array(x)` and `np.asarray(x)` keep the shape and values of `x`.
    fn converted(
        &self,
        source: &'ast ast::Expr,
        declared: Option<ArrayDtype>,
        depth: usize,
    ) -> ArrayFacts {
        let source = self.evaluate(source, depth);
        let facts = ArrayFacts {
            ndim: source.ndim,
            float64: source.float64,
            layout: if source.kind == ValueKind::Sequence {
                Layout::RowMajor
            } else {
                source.layout
            },
            ..ArrayFacts::array(declared.unwrap_or(source.dtype), source.shape)
        };
        facts.with_range(source.range)
    }

    /// Reads a shape argument. An unknown value may be an integer or a tuple.
    fn shape(&self, expr: &'ast ast::Expr, depth: usize) -> Option<Vec<Option<u64>>> {
        let dimensions = match expr {
            ast::Expr::Tuple(ast::ExprTuple { elts, .. })
            | ast::Expr::List(ast::ExprList { elts, .. }) => elts.as_slice(),
            single => std::slice::from_ref(single),
        };
        dimensions
            .iter()
            .map(|dimension| {
                self.is_integer(dimension, depth)
                    .then(|| self.length(dimension, depth))
            })
            .collect()
    }

    fn length(&self, expr: &'ast ast::Expr, depth: usize) -> Option<u64> {
        match expr {
            ast::Expr::NumberLiteral(number) => number.value.as_int()?.as_u64(),
            ast::Expr::Name(name) if depth < MAX_EXPRESSION_DEPTH => {
                let definitions = self.facts.local_definitions(name)?;
                let [definition] = definitions.as_slice() else {
                    return None;
                };
                self.length(self.facts.definition_value(*definition)?, depth + 1)
            }
            _ => None,
        }
    }

    fn is_integer(&self, expr: &'ast ast::Expr, depth: usize) -> bool {
        // A Python `int` annotation admits bool, which NumPy treats as a mask.
        match expr {
            ast::Expr::Name(_) => self.length(expr, depth).is_some(),
            ast::Expr::Attribute(attr) if matches!(attr.attr.as_str(), "ndim" | "size") => {
                self.evaluate(&attr.value, depth).kind == ValueKind::Array
            }
            ast::Expr::NumberLiteral(_) | ast::Expr::UnaryOp(_) => {
                let facts = self.evaluate(expr, depth);
                facts.kind == ValueKind::Scalar && facts.dtype == ArrayDtype::Int
            }
            _ => false,
        }
    }

    fn dtype_argument(&self, expr: &ast::Expr) -> (ArrayDtype, bool) {
        let member = self.facts.provider().library_member(expr, "numpy");
        let name = match expr {
            ast::Expr::StringLiteral(literal) => literal.value.to_str(),
            ast::Expr::Name(name) if self.facts.is_builtin(name) => name.id.as_str(),
            _ => member.as_deref().unwrap_or(""),
        };
        let dtype = match name {
            "float" | "float64" | "double" => return (ArrayDtype::RealFloat, true),
            "float16" | "float32" | "half" | "single" | "longdouble" => ArrayDtype::RealFloat,
            "int" | "int8" | "int16" | "int32" | "int64" | "intp" => ArrayDtype::Int,
            "bool" | "bool_" => ArrayDtype::Bool,
            "complex" | "complex64" | "complex128" => ArrayDtype::Complex,
            // This includes unsigned integers. Their sum is `uint64`, which becomes `float64` when
            // combined with a signed array.
            _ => ArrayDtype::Unknown,
        };
        (dtype, false)
    }
}

/// How a `NumPy` function builds its result.
#[derive(Clone, Copy)]
enum Family {
    /// Every element lies in the given range.
    Filled(f64, f64),
    Uninitialized,
    Linspace,
    Full,
    Identity,
    Convert,
    Diagonal,
    Elementwise,
    Reduction,
}

/// Parameters that the evaluator understands, in positional order. A call that passes any other
/// argument, such as `out=`, `axis=` or `like=`, stays unknown.
struct Signature {
    name: &'static str,
    parameters: &'static [&'static str],
    family: Family,
}

const fn signature(
    name: &'static str,
    parameters: &'static [&'static str],
    family: Family,
) -> Signature {
    Signature {
        name,
        parameters,
        family,
    }
}

const SIGNATURES: &[Signature] = &[
    signature("linspace", &["start", "stop", "num"], Family::Linspace),
    signature("zeros", &["shape", "dtype"], Family::Filled(0.0, 0.0)),
    signature("ones", &["shape", "dtype"], Family::Filled(1.0, 1.0)),
    signature("empty", &["shape", "dtype"], Family::Uninitialized),
    signature("full", &["shape", "fill_value", "dtype"], Family::Full),
    signature("eye", &["N", "M", "k", "dtype"], Family::Identity),
    signature("identity", &["n", "dtype"], Family::Identity),
    signature("array", &["object", "dtype"], Family::Convert),
    signature("asarray", &["a", "dtype"], Family::Convert),
    signature("diag", &["v"], Family::Diagonal),
    signature("abs", &["x"], Family::Elementwise),
    signature("exp", &["x"], Family::Elementwise),
    signature("log", &["x"], Family::Elementwise),
    signature("sqrt", &["x"], Family::Elementwise),
    signature("square", &["x"], Family::Elementwise),
    signature("max", &["a"], Family::Reduction),
    signature("mean", &["a"], Family::Reduction),
    signature("min", &["a"], Family::Reduction),
    signature("sum", &["a"], Family::Reduction),
];

fn number_facts(number: &ast::Number) -> ArrayFacts {
    let (dtype, value) = match number {
        ast::Number::Float(value) => (ArrayDtype::RealFloat, Some(*value)),
        ast::Number::Int(value) => (
            // NumPy stores a larger integer as `uint64` or `object`.
            if value.as_i64().is_some() {
                ArrayDtype::Int
            } else {
                ArrayDtype::Unknown
            },
            value
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .map(f64::from),
        ),
        ast::Number::Complex { .. } => (ArrayDtype::Complex, None),
    };
    ArrayFacts::scalar(dtype, value.and_then(|value| ValueRange::new(value, value)))
        .with_float64(true)
}

fn small_exponent(expr: &ast::Expr) -> Option<u8> {
    let ast::Number::Int(exponent) = &expr.as_number_literal_expr()?.value else {
        return None;
    };
    exponent
        .as_u8()
        .filter(|exponent| (1..=16).contains(exponent))
}

fn is_numeric(facts: &ArrayFacts) -> bool {
    matches!(facts.kind, ValueKind::Array | ValueKind::Scalar) && facts.dtype != ArrayDtype::Unknown
}

fn promote(left: ArrayDtype, right: ArrayDtype) -> ArrayDtype {
    use ArrayDtype::{Bool, Complex, Int, RealFloat, Unknown};
    match (left, right) {
        (Unknown, _) | (_, Unknown) => Unknown,
        (Complex, _) | (_, Complex) => Complex,
        (RealFloat, _) | (_, RealFloat) => RealFloat,
        (Int, _) | (_, Int) => Int,
        (Bool, Bool) => Bool,
    }
}

fn promotes_to_float64(left: &ArrayFacts, right: &ArrayFacts) -> bool {
    [left, right]
        .iter()
        .all(|arg| arg.float64 || matches!(arg.dtype, ArrayDtype::Bool | ArrayDtype::Int))
}

/// Combines two operands elementwise. Shapes that cannot broadcast raise, so they stay unknown.
fn broadcast(dtype: ArrayDtype, left: &ArrayFacts, right: &ArrayFacts) -> ArrayFacts {
    let shapes = left.shape.as_ref().zip(right.shape.as_ref());
    let shape = shapes.and_then(|(left, right)| broadcast_shapes(left, right));
    if shapes.is_some() && shape.is_none() {
        return ArrayFacts::unknown(false);
    }
    let rank = left
        .ndim
        .zip(right.ndim)
        .map(|(left, right)| left.max(right));
    let kind = if left.kind == ValueKind::Array || right.kind == ValueKind::Array {
        ValueKind::Array
    } else {
        ValueKind::Scalar
    };
    ArrayFacts {
        kind,
        dtype,
        ndim: rank,
        float64: dtype == ArrayDtype::RealFloat && promotes_to_float64(left, right),
        layout: if left.layout == right.layout {
            left.layout
        } else {
            Layout::Unknown
        },
        shape,
        pure: left.pure && right.pure,
        range: None,
    }
}

fn broadcast_shapes(left: &[Option<u64>], right: &[Option<u64>]) -> Option<Vec<Option<u64>>> {
    let rank = left.len().max(right.len());
    let aligned = |shape: &[Option<u64>], index: usize| {
        let missing = rank - shape.len();
        if index < missing {
            Some(1)
        } else {
            shape[index - missing]
        }
    };
    (0..rank)
        .map(
            |index| match (aligned(left, index), aligned(right, index)) {
                (Some(1), other) | (other, Some(1)) => Some(other),
                (None, known) | (known, None) => Some(known),
                (Some(left), Some(right)) => (left == right).then_some(Some(left)),
            },
        )
        .collect()
}

fn matrix_product(left: &ArrayFacts, right: &ArrayFacts) -> ArrayFacts {
    let dtype = promote(left.dtype, right.dtype);
    let known = left
        .shape
        .clone()
        .or_else(|| left.ndim.map(|n| vec![None; n]))
        .zip(
            right
                .shape
                .clone()
                .or_else(|| right.ndim.map(|n| vec![None; n])),
        );
    let shape = match known.as_ref().map(|(l, r)| (l.as_slice(), r.as_slice())) {
        // Different inner lengths raise.
        Some(([.., Some(left)], [Some(right)] | [Some(right), _])) if left != right => None,
        Some(([_], [_])) => {
            return ArrayFacts {
                pure: left.pure && right.pure,
                ..ArrayFacts::scalar(dtype, None)
            };
        }
        Some(([rows, _], [_, columns])) => Some(vec![*rows, *columns]),
        Some(([rows, _], [_])) => Some(vec![*rows]),
        Some(([_], [_, columns])) => Some(vec![*columns]),
        _ => None,
    };
    if shape.is_none() {
        return ArrayFacts::unknown(false);
    }
    ArrayFacts {
        pure: left.pure && right.pure,
        ..ArrayFacts::array(dtype, shape)
    }
}

/// `np.diag` builds a square matrix from a vector and reads the diagonal of a matrix.
fn diagonal(source: &ArrayFacts) -> ArrayFacts {
    if !matches!(source.kind, ValueKind::Array | ValueKind::Sequence) {
        return ArrayFacts::unknown(false);
    }
    let shape = match source.shape.as_deref() {
        Some([length]) => Some(vec![*length, *length]),
        Some([Some(rows), Some(columns)]) => Some(vec![Some(*rows.min(columns))]),
        Some([_, _]) => Some(vec![None]),
        _ => match source.ndim {
            Some(1) => Some(vec![None, None]),
            Some(2) => Some(vec![None]),
            _ => None,
        },
    };
    let zero = ValueRange {
        low: 0.0,
        high: 0.0,
    };
    // The diagonal of a matrix is a view, so a later write to the matrix changes it.
    let range = source
        .range
        .filter(|_| source.ndim == Some(1))
        .map(|range| range.cover(zero));
    ArrayFacts::array(source.dtype, shape).with_range(range)
}

fn elementwise(source: &ArrayFacts, function: &str) -> ArrayFacts {
    if source.kind != ValueKind::Array {
        return ArrayFacts::unknown(false);
    }
    let keeps_dtype = matches!(function, "abs" | "square");
    let dtype = match source.dtype {
        ArrayDtype::RealFloat => ArrayDtype::RealFloat,
        ArrayDtype::Int if keeps_dtype => ArrayDtype::Int,
        ArrayDtype::Int => ArrayDtype::RealFloat,
        _ => ArrayDtype::Unknown,
    };
    ArrayFacts {
        ndim: source.ndim,
        ..ArrayFacts::array(dtype, source.shape.clone())
    }
}

fn reduction(source: &ArrayFacts, function: &str) -> ArrayFacts {
    if source.kind != ValueKind::Array {
        return ArrayFacts::unknown(false);
    }
    let dtype = match (source.dtype, function) {
        (ArrayDtype::Int | ArrayDtype::Bool, "mean") => ArrayDtype::RealFloat,
        (ArrayDtype::Bool, "sum") => ArrayDtype::Int,
        (dtype, _) => dtype,
    };
    ArrayFacts::scalar(dtype, None)
}
