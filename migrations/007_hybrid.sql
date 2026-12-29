CREATE INDEX IF NOT EXISTS idx_claims_text_trgm ON claims USING gin(text gin_trgm_ops);
CREATE INDEX IF NOT EXISTS idx_evidence_quote_trgm ON evidence USING gin(quote gin_trgm_ops);
