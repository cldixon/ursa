// Numbers as the console shows them (URSA-92): the result table and the
// Inspector. Only what is shown changes; a copy, an export and the cell's
// tooltip keep the value's whole text.
//
//   shownNumber("1234567", "Int64")                  // "1,234,567"
//   shownNumber("0.30000000000000004", "Float64")    // "0.3"
//   shownNumber("1e-9", "Float64")                   // "1e-9"
//
// - Integers: grouped in thousands.
// - Floats: at most six significant digits, trailing zeros dropped, and no
//   exponent from 0.0001 to below 10^15. Past 10^5 the whole part is kept
//   (and grouped) and the fraction rounded away. Beyond that range, an
//   exponent with up to six significant digits. NaN and infinities as given.
// - Decimals: the integer part grouped, the scale's digits kept, as they are
//   exact.

/** Significant digits a float shows. */
const DIGITS = 6;

/** Which kind of number an engine type is: "int", "float", "decimal" or null. */
export function numberKind(type = "") {
  if (/^U?Int\d+/.test(type)) return "int";
  if (/^Float\d+/.test(type)) return "float";
  if (/^Decimal\d*/.test(type)) return "decimal";
  return null;
}

/** `digits` (an optional sign, then digits) grouped in thousands. */
function group(digits) {
  return digits.replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

const small = new Intl.NumberFormat("en-US", { maximumSignificantDigits: DIGITS });
const whole = new Intl.NumberFormat("en-US", { maximumFractionDigits: 0 });

/** A float, shown: see the top of this file. */
function float(n) {
  if (!Number.isFinite(n)) return String(n);
  if (n === 0) return "0";
  const abs = Math.abs(n);
  if (abs >= 1e-4 && abs < 1e5) return small.format(n);
  if (abs >= 1e5 && abs < 1e15) return whole.format(n);
  // An exponent: 1.23457e-7, with no trailing zeros.
  const [mantissa, exp] = n.toExponential(DIGITS - 1).split("e");
  return `${mantissa.replace(/\.?0+$/, "")}e${exp.replace(/^\+/, "")}`;
}

/**
 * The text a number of engine type `type` shows, from its whole text (as the
 * table copies it). Anything else, or text that is not a number, as given.
 */
export function shownNumber(text, type) {
  if (typeof text !== "string") return text;
  switch (numberKind(type)) {
    case "int":
      return /^-?\d+$/.test(text) ? group(text) : text;
    case "decimal": {
      const m = text.match(/^(-?\d+)(\.\d+)?$/);
      return m ? group(m[1]) + (m[2] ?? "") : text;
    }
    case "float": {
      const n = Number(text);
      return text.trim() === "" || Number.isNaN(n) ? text : float(n);
    }
  }
  return text;
}
