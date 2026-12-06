import os

from .models import Model


def main() -> None:
    model = Model("small")
    print(model.label())  # FAKE_ERROR


if __name__ == "__main__":
    main()
