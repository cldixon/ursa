// numbers.js: how the console's result table and Inspector show numbers
// (URSA-92). Only what is shown changes; the whole text is kept elsewhere.
import { expect, test } from "bun:test";
// @ts-expect-error: a plain module of the console.
import { numberKind, shownNumber } from "../console/numbers.js";

test("integers are grouped in thousands", () => {
  expect(shownNumber("0", "Int64")).toBe("0");
  expect(shownNumber("999", "Int32")).toBe("999");
  expect(shownNumber("1234567", "Int64")).toBe("1,234,567");
  expect(shownNumber("-1234567", "Int64")).toBe("-1,234,567");
  expect(shownNumber("18446744073709551615", "UInt64")).toBe("18,446,744,073,709,551,615");
});

test("floats show six significant digits, with no binary noise", () => {
  expect(shownNumber("0.30000000000000004", "Float64")).toBe("0.3");
  expect(shownNumber("0.10000000149011612", "Float32")).toBe("0.1");
  expect(shownNumber("0.14285714285714285", "Float64")).toBe("0.142857");
  expect(shownNumber("3.3333332538604736", "Float32")).toBe("3.33333");
  expect(shownNumber("2", "Float64")).toBe("2");
  expect(shownNumber("-0.5", "Float64")).toBe("-0.5");
  expect(shownNumber("0", "Float64")).toBe("0");
  expect(shownNumber("12345.678", "Float64")).toBe("12,345.7");
});

test("large floats keep their whole part, grouped; tiny and huge ones an exponent", () => {
  expect(shownNumber("1234567.891", "Float64")).toBe("1,234,568");
  expect(shownNumber("0.0001", "Float64")).toBe("0.0001");
  expect(shownNumber("1e-9", "Float64")).toBe("1e-9");
  expect(shownNumber("1.2345678e-7", "Float64")).toBe("1.23457e-7");
  expect(shownNumber("1e+21", "Float64")).toBe("1e21");
});

test("NaN and the infinities as given", () => {
  expect(shownNumber("NaN", "Float64")).toBe("NaN");
  expect(shownNumber("Infinity", "Float64")).toBe("Infinity");
  expect(shownNumber("-Infinity", "Float64")).toBe("-Infinity");
});

test("decimals keep their digits, grouped", () => {
  expect(shownNumber("1234567.50", "Decimal128(10, 2)")).toBe("1,234,567.50");
  expect(shownNumber("-0.05", "Decimal128(4, 2)")).toBe("-0.05");
});

test("anything else is left as it is", () => {
  expect(shownNumber("1234567", "Utf8")).toBe("1234567");
  expect(shownNumber(null, "Int64")).toBe(null);
  expect(numberKind("Utf8View")).toBe(null);
  expect(numberKind("Float32")).toBe("float");
});
