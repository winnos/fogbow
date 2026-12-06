import pytest

from app.models import Metrics


def test_baseline(model):
    assert model.label() == "model:baseline"


class TestModel:
    def test_default_steps(self):
        assert Metrics().steps == 32

    @pytest.mark.parametrize("steps, expected", [
        (1, 2),
        (2, 4),
        (3, 7),
    ])
    def test_scale(self, steps, expected):
        assert Metrics(steps * 2).steps == expected
