import type { DecisionsResponse, DecisionDetail, ProvenanceResponse } from "./decisions";

// Shared decision fixtures used by both the Playwright e2e mocks and the
// DecisionsPage unit tests, so the duplicated literal blocks collapse
// into a single definition (Sonar duplication gate).

export const mockDecisionsList: DecisionsResponse = {
  decisions: [
    {
      id: "decision-1",
      title: "Use React Flow for graph visualization",
      status: "proposed",
      created: "2024-01-15T00:00:00.000Z",
      modified: "2024-06-01T00:00:00.000Z",
      confidence: 85,
      evidence_count: 2,
      entity_tags: [{ uri: "entity:react-flow", label: "React Flow" }],
    },
    {
      id: "decision-2",
      title: "Keep API REST-only for web UI",
      status: "proposed",
      created: "2024-02-01T00:00:00.000Z",
      modified: "2024-06-02T00:00:00.000Z",
      confidence: 92,
      evidence_count: 3,
      entity_tags: [],
    },
    {
      id: "decision-3",
      title: "Archive old design",
      status: "superseded",
      created: "2023-01-01T00:00:00.000Z",
      modified: "2024-01-01T00:00:00.000Z",
      confidence: 45,
      evidence_count: 1,
      entity_tags: [{ uri: "entity:old-design", label: "Old Design" }],
    },
  ],
  count: 3,
  total: 3,
};

export const mockDetailDecision: DecisionDetail = {
  id: "decision-1",
  title: "Use React Flow for graph visualization",
  status: "proposed",
  created: "2024-01-15T00:00:00.000Z",
  modified: "2024-06-01T00:00:00.000Z",
  confidence: 85,
  summary: "React Flow provides the best balance of features and performance for our graph visualization needs.",
  context: "Need interactive graph visualization for the knowledge base",
  outcome: "Selected React Flow for its customization and TypeScript support",
  rationale: "React Flow provides the best balance of features and performance",
  alternatives: ["D3.js", "Vis.js", "Sigma.js"],
  evidence: [
    { source: "benchmark-1", content: "React Flow scored highest on performance tests" },
    { source: "user-research", content: "Developers prefer React Flow's API" },
  ],
  entities: [
    { uri: "entity:react-flow", label: "React Flow" },
    { uri: "entity:graph-viz", label: "Graph Visualization" },
  ],
  related_decision_ids: ["decision-2"],
};

export const mockProvenance: ProvenanceResponse = {
  chain: [
    { step: "observation-1", label: "Initial research on graph libraries", source: "research-notes.md" },
    { step: "decision-1", label: "Spike implementation comparison", source: "spike-2024-01.md" },
  ],
  count: 2,
};
