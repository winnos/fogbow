"""Shared fixtures for the training sample."""

import pytest

from app.models import Model


@pytest.fixture
def model():
    return Model.baseline()
