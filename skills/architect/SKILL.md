---
name: architect
description: "Produces the shape of a change before any code: contracts, types, signatures and module boundaries. Follows an existing pattern, or sketches two shapes and picks one, and runs arena only for a large or contested design. Use for /taith:architect, 'architect this', or as the shape step of design."
disable-model-invocation: true
---

# Architect

Sketch the shape of a change: the contracts between components, then the types, function signatures and module boundaries, with `not implemented` bodies. Nothing is implemented here. Slices do that.

The **design** skill calls this step. The bug-fix, perf-issue and refactoring playbooks call it when a fix crosses a function boundary. A person can type it alone.

Read the **codebase-designing** skill (`../codebase-designing/SKILL.md`) first. Its terms are the language of every sketch. Read the **show-me** skill (`../show-me/SKILL.md`) for the views a sketch is drawn with.

## Ground

Trace every system the change touches. Naming a file is not grounding.

- In a feature, read the lines `research.md` cites for the decision in hand. For a gap, send one lookup through the **how** skill (`../how/SKILL.md`).
- Outside a feature, run a **how** walkthrough over the affected subsystems.
- If the design redefines ownership or layering, run the **why** skill (`../why/SKILL.md`) on the existing shape, so its rationale becomes a constraint and not a guess.

## Sketch

Take one of three paths, and say which and why in a sentence or two.

- **Follow the pattern.** The change fits a pattern the grounding found, and adds or moves no interface. Write one sketch that follows it, and name the pattern with its file pointer.
- **Sketch two shapes.** Otherwise, sketch two different shapes and pick the one where each piece of state has one owner, each task has one way to do it, and callers need to know least. Write each caller's usage first and derive the types from it.
- **Arena.** For a large or contested design, or when the person asks, run the **arena** skill (`../arena/SKILL.md`) instead of sketching alone. Pass `references/runner-prompt.md` as each runner's prompt, with a different constraint per runner from the list in that file. Runners use the `architect runner` role in the role sheet (`../lead/references/roles.md`). The judge is the cross-vendor seat.

For a small change, the output is one file of new types and signatures. For larger work, it is a module map and the type definitions. Draw it with the show-me views:

- **Contracts between components.** A Mermaid diagram for each main flow. Endpoint and message shapes, and schemas in the project's own language or ORM. Show today's flow and the proposed one.
- **Code shape.** A file-tree diff, signatures, a dependency map, and a call tree or component tree where control flow or UI structure is the point. Choose the views that expose a decision. The outline carries the full file list.

Inside the design skill, fold the result into `design.md`: contracts into System design, code shape into Program design, and each choice with its rejected alternative into Decisions. Do not keep a second copy. Typed alone, show the sketch and the choice to the person and stop. Use the **interrogate** skill (`../interrogate/SKILL.md`) for adversarial pressure on a contested sketch.

When the person rejects the shape, treat the objection as grounding and sketch again. Do not patch the rejected sketch.

## When the build shows the shape is wrong

This rule is for the lead during the build. When workarounds repeat across unrelated slices, types need escape hatches to compile, or two workers report the same deviation from a designed interface, stop the build and redesign instead of patching. Run a **how** walkthrough over what has been built, redesign as if the new constraints had been known on day one, remove before you add, then return to design's decision questions and the outline for the slices that remain. A few edge cases do not condemn a design.
