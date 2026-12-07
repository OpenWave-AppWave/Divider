# Specification Quality Checklist: Task from Issue, Worktree per Task

**Purpose**: Validate specification completeness and quality before proceeding to planning
**Created**: 2026-12-01
**Feature**: [spec.md](../spec.md)

## Content Quality

- [x] No implementation details (languages, frameworks, APIs)
- [x] Focused on user value and business needs
- [x] Written for non-technical stakeholders
- [x] All mandatory sections completed

## Requirement Completeness

- [x] No [NEEDS CLARIFICATION] markers remain
- [x] Requirements are testable and unambiguous
- [x] Success criteria are measurable
- [x] Success criteria are technology-agnostic (no implementation details)
- [x] All acceptance scenarios are defined
- [x] Edge cases are identified
- [x] Scope is clearly bounded
- [x] Dependencies and assumptions identified

## Feature Readiness

- [x] All functional requirements have clear acceptance criteria
- [x] User scenarios cover primary flows
- [x] Feature meets measurable outcomes defined in Success Criteria
- [x] No implementation details leak into specification

## Notes

- The spec names user-visible artefacts that are part of the product surface, not implementation:
  the branch pattern `<KEY>-<slug>`, the worktree folder `<repository>.worktrees/<branch>`, CLI
  command names, `$EDITOR`, and "GitHub CLI on the host" (an existing tool the owner signs in to).
  The external-text frame is described by behaviour (cannot be closed from inside); its markup is
  in contracts/prompt.md.
- Owner questions (constitution workflow step 2) were answered from round 11 #6–7, round 10 and
  ADR-008; the remaining choices are recorded as the Clarifications session and research.md
  "Decisions taken while the owner was away" (D1–D15).
