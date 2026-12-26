import type { JsonObject, JsonValue } from "$lib/api";
import { humanName } from "$lib/apps/humanName";

export interface JsonSchemaField {
  name: string;
  title: string;
  type: string;
  input: "single-line" | "multiline";
  description: string;
  required: boolean;
  /** The choices of a string property with an `enum`; shown as a menu. */
  options?: string[];
  minLength?: number;
  maxLength?: number;
  minimum?: number;
  maximum?: number;
  /** Must not stay empty once every named setting has one of these values. */
  requiredWhen?: Record<string, string[]>;
}

interface PropertySchema {
  type?: string | string[];
  title?: string;
  description?: string;
  minLength?: number;
  maxLength?: number;
  minimum?: number;
  maximum?: number;
  enum?: unknown;
  "x-kestral-input"?: string;
  "x-kestral-required-when"?: Record<string, string[]>;
}

const supportedFieldTypes = new Set(["string", "integer", "number", "boolean"]);
const schemaCompositionKeywords = [
  "$ref",
  "$dynamicRef",
  "allOf",
  "anyOf",
  "oneOf",
  "not",
  "if",
  "then",
  "else",
];
const unsupportedObjectFormKeywords = [
  "const",
  "enum",
  "minProperties",
  "patternProperties",
  "propertyNames",
  "dependentRequired",
  "dependentSchemas",
  "unevaluatedProperties",
];
const unsupportedPropertyFormKeywords = [
  "const",
  "pattern",
  "format",
  "multipleOf",
  "exclusiveMinimum",
  "exclusiveMaximum",
];

function usesSchemaComposition(schema: Record<string, unknown>): boolean {
  return schemaCompositionKeywords.some((keyword) => keyword in schema);
}

function usesUnsupportedObjectFormKeyword(schema: Record<string, unknown>): boolean {
  return unsupportedObjectFormKeywords.some((keyword) => keyword in schema);
}

function usesUnsupportedPropertyFormKeyword(schema: Record<string, unknown>): boolean {
  return unsupportedPropertyFormKeywords.some((keyword) => keyword in schema);
}

function isStringMenu(property: PropertySchema): boolean {
  return property.type === "string"
    && Array.isArray(property.enum)
    && property.enum.length > 0
    && property.enum.every((option) => typeof option === "string" && option !== "");
}

/** The one scalar type of a property that may also be `null`, else null. */
function nullableScalar(type: PropertySchema["type"]): string | null {
  if (!Array.isArray(type) || type.length !== 2 || !type.includes("null")) return null;
  return type.find((entry) => entry !== "null") ?? null;
}

/**
 * `omitNull` also accepts optional properties that may be `null`: the form
 * leaves an empty one out. Only for a form that offers JSON for the rest.
 */
export function supportsJsonSchemaForm(schema: JsonObject, { omitNull = false } = {}): boolean {
  if (schema.type !== "object"
    || usesSchemaComposition(schema)
    || usesUnsupportedObjectFormKeyword(schema)) return false;
  if ("additionalProperties" in schema
    && schema.additionalProperties !== false
    && schema.additionalProperties !== undefined) return false;
  // A schema may require keys without declaring their property schemas. Those
  // inputs need the JSON editor, not an empty scalar form.
  const properties = schema.properties === undefined ? {} : schema.properties;
  if (typeof properties !== "object" || properties === null || Array.isArray(properties)) {
    return false;
  }
  const propertyNames = new Set(Object.keys(properties));
  if (Array.isArray(schema.required)
    && schema.required.some((name) => typeof name !== "string" || !propertyNames.has(name))) {
    return false;
  }
  const required = new Set(Array.isArray(schema.required) ? schema.required : []);
  return Object.entries(properties).every(([name, property]) => {
    if (typeof property !== "object" || property === null || Array.isArray(property)) return false;
    const propertySchema = property as PropertySchema & Record<string, unknown>;
    const type = omitNull && !required.has(name)
      ? nullableScalar(propertySchema.type) ?? propertySchema.type
      : propertySchema.type;
    return !usesSchemaComposition(propertySchema)
      && !usesUnsupportedPropertyFormKeyword(propertySchema)
      && (!("enum" in propertySchema) || isStringMenu(propertySchema))
      && typeof type === "string"
      && supportedFieldTypes.has(type);
  });
}

function requireSafeJsonNumbers(value: JsonValue, path = "input"): void {
  if (typeof value === "number") {
    if (!Number.isFinite(value)) {
      throw new Error(`${path} contains a non-finite number.`);
    }
    if (Number.isInteger(value) && !Number.isSafeInteger(value)) {
      throw new Error(`${path} contains an integer outside JavaScript's safe range.`);
    }
    return;
  }
  if (Array.isArray(value)) {
    value.forEach((entry, index) => requireSafeJsonNumbers(entry, `${path}[${index}]`));
    return;
  }
  if (typeof value === "object" && value !== null) {
    for (const [key, entry] of Object.entries(value)) {
      requireSafeJsonNumbers(entry, `${path}.${key}`);
    }
  }
}

export function parseJsonObjectInput(source: string): JsonObject {
  let value: unknown;
  try {
    value = JSON.parse(source);
  } catch {
    throw new Error("Enter valid JSON.");
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new Error("Input must be a JSON object.");
  }
  const object = value as JsonObject;
  requireSafeJsonNumbers(object);
  return object;
}

/**
 * The fields of a form: required ones first, then by title. The host does not
 * keep the order in which a schema lists its properties.
 */
export function schemaFields(schema: JsonObject): JsonSchemaField[] {
  const properties = (schema.properties ?? {}) as Record<string, PropertySchema>;
  const required = new Set(((schema.required ?? []) as JsonValue[]).map(String));
  const fields: JsonSchemaField[] = Object.entries(properties).map(([name, property]) => ({
    name,
    title: property.title && property.title !== name ? property.title : humanName(name),
    type: nullableScalar(property.type) ?? (property.type as string | undefined) ?? "string",
    input: property["x-kestral-input"] === "multiline" ? "multiline" : "single-line",
    description: property.description ?? "",
    required: required.has(name),
    minLength: property.minLength,
    maxLength: property.maxLength,
    minimum: property.minimum,
    maximum: property.maximum,
    requiredWhen: property["x-kestral-required-when"],
    ...(isStringMenu(property) ? { options: property.enum as string[] } : {}),
  }));
  return fields.sort((a, b) => Number(b.required) - Number(a.required) || a.title.localeCompare(b.title));
}

export function toInputValue(value: JsonValue | undefined): string {
  if (value === undefined || value === null) return "";
  if (typeof value === "boolean") return value ? "true" : "false";
  if (typeof value === "number") return String(value);
  if (typeof value === "string") return value;
  return JSON.stringify(value);
}

export function coerceFieldValue(type: string, rawValue: string): JsonValue {
  const value = rawValue.trim();
  if (type === "integer") {
    const parsed = Number(value);
    if (!Number.isInteger(parsed)) throw new Error("must be a whole number");
    if (!Number.isSafeInteger(parsed)) throw new Error("is too large");
    return parsed;
  }
  if (type === "number") {
    const parsed = Number(value);
    if (!Number.isFinite(parsed)) throw new Error("must be a number");
    if (Number.isInteger(parsed) && !Number.isSafeInteger(parsed)) {
      throw new Error("is too large");
    }
    return parsed;
  }
  if (type === "boolean") {
    if (value !== "true" && value !== "false") {
      throw new Error("must be true or false");
    }
    return value === "true";
  }
  return rawValue;
}

/** Whether the values shown now make this field necessary, and which do. */
export function neededFor(
  field: JsonSchemaField,
  fields: JsonSchemaField[],
  values: Record<string, string>,
): string | null {
  const conditions = Object.entries(field.requiredWhen ?? {});
  if (conditions.length === 0) return null;
  if (!conditions.every(([name, choices]) => choices.includes(values[name] ?? ""))) return null;
  return conditions
    .map(([name]) => `${fields.find((other) => other.name === name)?.title ?? name} is ${values[name]}`)
    .join(" and ");
}

export function collectJsonObject(
  schema: JsonObject,
  values: Record<string, string>,
): JsonObject {
  const collected: JsonObject = {};
  const fields = schemaFields(schema);
  for (const field of fields) {
    const present = Object.prototype.hasOwnProperty.call(values, field.name);
    const raw = values[field.name] ?? "";
    const blank = raw.trim() === "";
    const reason = blank ? neededFor(field, fields, values) : null;
    if (reason) throw new Error(`${field.title} is required when ${reason}`);
    if (!present) {
      if (field.required) throw new Error(`${field.title} is required`);
      continue;
    }
    if (blank && !field.required) continue;
    if (blank && field.type !== "string") {
      throw new Error(`${field.title} is required`);
    }
    try {
      const coerced = coerceFieldValue(field.type, raw);
      if (field.options && !field.options.includes(raw)) {
        throw new Error(`must be one of ${field.options.join(", ")}`);
      }
      if (typeof coerced === "string") {
        const length = Array.from(coerced).length;
        if (field.minLength !== undefined && length < field.minLength) {
          throw new Error(`must be at least ${field.minLength} characters`);
        }
        if (field.maxLength !== undefined && length > field.maxLength) {
          throw new Error(`must be at most ${field.maxLength} characters`);
        }
      }
      if (typeof coerced === "number") {
        if (field.minimum !== undefined && coerced < field.minimum) {
          throw new Error(`must be at least ${field.minimum}`);
        }
        if (field.maximum !== undefined && coerced > field.maximum) {
          throw new Error(`must be at most ${field.maximum}`);
        }
      }
      collected[field.name] = coerced;
    } catch (error) {
      throw new Error(`${field.title} ${String((error as Error).message)}`);
    }
  }
  return collected;
}
