"""The secrets table (config.SECRETS): one row per keychain secret drives everything else."""

from __future__ import annotations

import pytest

from bureau import config
from bureau.__main__ import main
from bureau.providers.common.github import GithubConfig
from bureau.providers.common.transit_app import TransitAppConfig
from bureau.providers.common.transit_stm import TransitConfig

# What users rely on: renaming any of these breaks their setup.
KNOWN = {
    "token": ("BUREAU_TOKEN", "board-token", "set-token"),
    "stm": ("BUREAU_STM_KEY", "stm-api-key", "set-stm-key"),
    "transit": ("BUREAU_TRANSIT_KEY", "transit-app-api-key", "set-transit-key"),
    "github": ("BUREAU_GITHUB_TOKEN", "github-token", "set-github-token"),
    "govee": ("BUREAU_GOVEE_KEY", "govee-api-key", "set-govee-key"),
}


def test_names_are_the_ones_users_have():
    assert {s.name: (s.env, s.keyring_user, s.command) for s in config.SECRETS} == KNOWN


def _loaded() -> config.Config:
    return config.Config(token="v-token", transit=TransitConfig(api_key="v-stm"),
                         transit_app=TransitAppConfig(api_key="v-transit"), github=GithubConfig(token="v-github"),
                         govee_api_key="v-govee")


def test_every_secret_is_in_the_redaction_list_and_in_doctor():
    cfg = _loaded()
    hidden = config.secrets(cfg)
    sources = config.secret_sources(cfg)
    for sec in config.SECRETS:
        assert sec.value(cfg) == f"v-{sec.name}"
        assert sec.value(cfg) in hidden, sec.name
        assert sources[sec.label][0] == sec.value(cfg)


def test_environment_overrides_the_keychain(monkeypatch):
    for sec in config.SECRETS:
        monkeypatch.setenv(sec.env, f"env-{sec.name}")
        assert config.get_secret(sec.name) == f"env-{sec.name}"
    assert config.secret_sources(_loaded())["GitHub token"][1] == "$BUREAU_GITHUB_TOKEN"


@pytest.mark.parametrize("sec", config.SECRETS, ids=lambda s: s.command)
def test_set_commands_store_the_typed_value(sec, monkeypatch, capsys):
    stored = {}
    monkeypatch.setattr(config, "set_secret", lambda name, value: stored.update({name: value}))
    monkeypatch.setattr("getpass.getpass", lambda prompt: f" typed-{sec.name} ")
    main([sec.command])
    assert stored == {sec.name: f"typed-{sec.name}"}
    assert "saved to the OS keychain" in capsys.readouterr().out
