"""Shared fixtures for ferric Python binding tests."""

import os

import pytest
import ferric

# Tests that need the `testing` feature are skipped without it. Where the
# feature is meant to be on, that would hide that they no longer run.
if os.environ.get("FERRIC_REQUIRE_TESTING"):
    assert hasattr(ferric, "engine_instance_count"), "built without `testing`"


@pytest.fixture
def engine():
    """A fresh default engine."""
    return ferric.Engine()


@pytest.fixture
def engine_with_rule():
    """An engine with a simple rule loaded and reset."""
    return ferric.Engine.from_source(
        '(defrule greet (greeting ?x) => (assert (greeted ?x)))'
    )


@pytest.fixture
def engine_with_deffacts():
    """An engine with deffacts loaded and reset."""
    return ferric.Engine.from_source(
        '(deffacts startup (color red) (color blue))'
    )
