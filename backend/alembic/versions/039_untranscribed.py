"""Where a transcription has holes.

transcriptions.untranscribed: the stretches where VoxHub heard speech and gave
no text, [{"start", "end", "reason": "error" | "no_text"}]. NULL when the
transcript is complete, and on rows that predate the column.

Note: alembic_version.version_num is VARCHAR(32); keep revision ids <= 32 chars.

Revision ID: 039_untranscribed
Revises: 038_voice_people
"""
from alembic import op
import sqlalchemy as sa

revision = "039_untranscribed"
down_revision = "038_voice_people"
branch_labels = None
depends_on = None


def upgrade() -> None:
    op.add_column("transcriptions", sa.Column("untranscribed", sa.JSON(), nullable=True))


def downgrade() -> None:
    op.drop_column("transcriptions", "untranscribed")
