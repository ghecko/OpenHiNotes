"""Review of a transcript by the LLM, and what the transcription model did with the vocabulary.

transcriptions.review_requested: the review was asked for when the
transcription was queued; it runs once the transcript is there.
transcriptions.review_status: NULL (never reviewed), pending, running,
completed or failed. transcriptions.review: the corrections made, the
suggestions, and the text each changed segment had before, to undo them.
transcriptions.vocabulary_bias: "used" or "ignored" when the vocabulary was
sent to the transcription model as context_bias, NULL when it was not sent.

Reviews stay refused until an admin turns on the transcript_review_enabled
setting.

Note: alembic_version.version_num is VARCHAR(32); keep revision ids <= 32 chars.

Revision ID: 037_transcript_review
Revises: 036_api_keys
"""
from alembic import op
import sqlalchemy as sa

revision = "037_transcript_review"
down_revision = "036_api_keys"
branch_labels = None
depends_on = None


def upgrade() -> None:
    op.add_column(
        "transcriptions",
        sa.Column("review_requested", sa.Boolean(), nullable=False, server_default="false"),
    )
    op.add_column("transcriptions", sa.Column("review_status", sa.String(16), nullable=True))
    op.add_column("transcriptions", sa.Column("review", sa.JSON(), nullable=True))
    op.add_column("transcriptions", sa.Column("vocabulary_bias", sa.String(16), nullable=True))
    op.create_index("ix_transcriptions_review_status", "transcriptions", ["review_status"])


def downgrade() -> None:
    op.drop_index("ix_transcriptions_review_status", table_name="transcriptions")
    op.drop_column("transcriptions", "vocabulary_bias")
    op.drop_column("transcriptions", "review")
    op.drop_column("transcriptions", "review_status")
    op.drop_column("transcriptions", "review_requested")
