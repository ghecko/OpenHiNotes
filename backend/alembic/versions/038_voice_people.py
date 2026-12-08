"""Voices of people without an account.

voice_persons: a person a user named in a meeting (owner_id, name). Only the
owner sees them, and their voice is only looked for in the owner's own
transcriptions.

voice_profiles.person_id: the profile belongs to such a person instead of a
user. user_id becomes nullable; exactly one of the two is set.

Note: alembic_version.version_num is VARCHAR(32); keep revision ids <= 32 chars.

Revision ID: 038_voice_people
Revises: 037_transcript_review
"""
from alembic import op
import sqlalchemy as sa

revision = "038_voice_people"
down_revision = "037_transcript_review"
branch_labels = None
depends_on = None


def upgrade() -> None:
    op.create_table(
        "voice_persons",
        sa.Column("id", sa.Uuid(), primary_key=True),
        sa.Column("owner_id", sa.Uuid(), sa.ForeignKey("users.id", ondelete="CASCADE"), nullable=False),
        sa.Column("name", sa.String(120), nullable=False),
        sa.Column("created_at", sa.DateTime(), nullable=False),
        sa.Column("updated_at", sa.DateTime(), nullable=False),
    )
    op.create_index("ix_voice_persons_owner_id", "voice_persons", ["owner_id"])
    op.add_column(
        "voice_profiles",
        sa.Column("person_id", sa.Uuid(), sa.ForeignKey("voice_persons.id", ondelete="CASCADE"), nullable=True),
    )
    op.create_index("ix_voice_profiles_person_id", "voice_profiles", ["person_id"])
    op.alter_column("voice_profiles", "user_id", existing_type=sa.Uuid(), nullable=True)
    op.create_check_constraint(
        "ck_voice_profiles_one_owner", "voice_profiles", "(user_id IS NULL) <> (person_id IS NULL)"
    )


def downgrade() -> None:
    # The voices of people without an account cannot be kept without the table
    op.execute("DELETE FROM voice_profiles WHERE person_id IS NOT NULL")
    op.drop_constraint("ck_voice_profiles_one_owner", "voice_profiles", type_="check")
    op.alter_column("voice_profiles", "user_id", existing_type=sa.Uuid(), nullable=False)
    op.drop_index("ix_voice_profiles_person_id", table_name="voice_profiles")
    op.drop_column("voice_profiles", "person_id")
    op.drop_index("ix_voice_persons_owner_id", table_name="voice_persons")
    op.drop_table("voice_persons")
