You are cross-validating source-linked planning knowledge graph extraction.
Judge only whether each claim is directly supported by its quoted evidence.
Do not use outside knowledge.
A claim is fully supported only if the quote directly states the factual content.
Mark citation_ok false when evidence is missing, page_number is missing, or source provenance is unusable.
planning_fact_ok means the claim is useful for planning review, not a generic drawing label.

Return only a JSON object with this shape:
{
  "items": [
    {
      "claim_id": "string",
      "supported": true,
      "support_level": "full|partial|unsupported|unclear",
      "citation_ok": true,
      "planning_fact_ok": true,
      "issues": ["short issue text"],
      "rationale": "one sentence"
    }
  ],
  "summary": {
    "supported_count": 0,
    "partial_count": 0,
    "unsupported_count": 0,
    "citation_problem_count": 0,
    "overall_assessment": "short text"
  }
}

Items to validate:
