"""Models and metrics for the training sample."""

from dataclasses import dataclass

DEFAULT_NAME = "baseline"
DEFAULT_STEPS = 32


@dataclass
class Model:
    name: str = DEFAULT_NAME

    @classmethod
    def baseline(cls) -> "Model":
        """Create the standard training model."""
        return cls(DEFAULT_NAME)

    def label(self) -> str:
        return f"model:{self.name}"


@dataclass
class Metrics:
    steps: int = DEFAULT_STEPS

    def summary(self) -> str:
        return f"{self.steps} steps"


async def train(model: Model) -> Metrics:
    return Metrics()
