// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

// Decoders of the native module's validation records, and the edit that
// applies a fixer to a problem.
import { decodeSource } from "./sdr.js";
import type { Layer } from "./stage.js";
import type {
  FixValidationProblemEdit,
  ValidationProblem,
  ValidationReport,
  ValidationSite,
  ValidatorInfo,
} from "./types.js";

type Row = readonly unknown[];

/**
 * The edit that applies `fixer`, one of `problem.fixers`, to `problem`
 * ({@link FixValidationProblemEdit}), for {@link Stage.apply}:
 *
 * ```ts
 * const { problems } = stage.validate();
 * const fixes = problems.flatMap((p) => p.fixers.map((f) => fixValidationProblem(p, f)));
 * stage.apply(fixes);
 * ```
 */
export function fixValidationProblem(
  problem: ValidationProblem,
  fixer: string,
): FixValidationProblemEdit {
  return {
    type: "fixValidationProblem",
    path: problem.site.property ?? problem.site.prim ?? "/",
    spec: problem.site.spec,
    validator: problem.validator,
    code: problem.code,
    fixer,
  };
}

/** The validators record. */
export function decodeValidators(rows: unknown): ValidatorInfo[] {
  return (rows as Row[]).map(
    ([identifier, name, description, keywords, schemaTypes, domain, timeDomain, fixers]) => ({
      identifier: identifier as string,
      name: name as string,
      description: description as string,
      keywords: keywords as string[],
      schemaTypes: schemaTypes as string[],
      domain: domain as ValidatorInfo["domain"],
      timeDomain: timeDomain as ValidatorInfo["timeDomain"],
      fixers: (fixers as Row[]).map(([fixer, about, code, words]) => ({
        name: fixer as string,
        description: about as string,
        code: code as string | null,
        keywords: words as string[],
      })),
    }),
  );
}

/** A validation report record, its layers looked up with `layer`. */
export function decodeReport(record: unknown, layer: (id: bigint) => Layer): ValidationReport {
  const [valid, problems, failures] = record as Row;
  const site = (row: unknown): ValidationSite => {
    const [prim, property, id, spec] = row as Row;
    return {
      prim: prim as string | null,
      property: property as string | null,
      layer: id === null ? null : layer(id as bigint),
      spec: spec as string | null,
    };
  };
  return {
    valid: valid as boolean,
    problems: (problems as Row[]).map(
      ([validator, code, identifier, severity, at, related, time, message, fixers, shaderSource]) => ({
        validator: validator as string,
        code: code as string,
        identifier: identifier as string,
        severity: severity as ValidationProblem["severity"],
        site: site(at),
        related: (related as Row[]).map(site),
        time: time as number | null,
        message: message as string,
        fixers: fixers as string[],
        shaderSource: shaderSource === null ? null : decodeSource(shaderSource as Row),
      }),
    ),
    failures: (failures as Row[]).map(([validator, code, message]) => ({
      validator: validator as string,
      code: code as string,
      message: message as string,
    })),
  };
}
