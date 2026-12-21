-- A neutral end for a subject that ends without a decision (plan 0031).
-- Alone in its migration: a new enum value cannot be used in the
-- transaction that adds it.
alter type subject_status add value if not exists 'closed' after 'done';
