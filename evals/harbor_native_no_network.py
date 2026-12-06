# SPDX-License-Identifier: Apache-2.0
"""Harbor Docker provider with a fail-closed native no-network fallback."""

from __future__ import annotations

import asyncio
import os
import tempfile
from pathlib import Path
from typing import Any, Sequence

from harbor.environments.base import ExecResult
from harbor.environments.capabilities import EnvironmentCapabilities
from harbor.environments.docker.docker import DockerEnvironment
from harbor.models.task.config import NetworkMode, NetworkPolicy


class DockerNativeNoNetworkEnvironment(DockerEnvironment):
    """Use Docker's network namespace for static no-network environments."""

    def __init__(
        self,
        *args: Any,
        environment_dir: Path,
        network_policy: NetworkPolicy | None = None,
        phase_network_policies: Sequence[NetworkPolicy] = (),
        extra_docker_compose: Sequence[Path | str] | None = None,
        **kwargs: Any,
    ) -> None:
        startup = network_policy or NetworkPolicy(network_mode=NetworkMode.PUBLIC)
        phases = list(phase_network_policies)
        policies = [startup, *phases]
        non_public = [policy for policy in policies if policy.network_mode != NetworkMode.PUBLIC]
        self._native_no_network = bool(non_public) and all(
            policy.network_mode == NetworkMode.NO_NETWORK for policy in policies
        )
        self._native_compose_dir: tempfile.TemporaryDirectory[str] | None = None
        self._legacy_build_compose_dir: tempfile.TemporaryDirectory[str] | None = None
        self._legacy_build_overlay: Path | None = None
        self._preparing_logs_for_host = False

        if non_public and not self._native_no_network:
            raise ValueError(
                "Docker native isolation supports only an environment whose "
                "baseline and every phase are no-network"
            )

        overlays = list(extra_docker_compose or [])
        if self._native_no_network:
            if (environment_dir / "docker-compose.yaml").exists() or overlays:
                raise ValueError(
                    "Docker native isolation cannot prove full isolation for "
                    "a task-defined or run-provided multi-service Compose environment"
                )
            self._native_compose_dir = tempfile.TemporaryDirectory()
            overlay = Path(self._native_compose_dir.name) / "docker-native-no-network.yaml"
            overlay.write_text(
                "services:\n  main:\n    network_mode: none\n",
                encoding="utf-8",
            )
            overlays.append(overlay)

        public = NetworkPolicy(network_mode=NetworkMode.PUBLIC)
        super().__init__(
            *args,
            environment_dir=environment_dir,
            network_policy=public if self._native_no_network else startup,
            phase_network_policies=(
                [public for _ in phases] if self._native_no_network else phases
            ),
            extra_docker_compose=overlays,
            **kwargs,
        )
        if self._native_no_network:
            self._network_policy = startup
            self._phase_network_policies = phases

    @property
    def capabilities(self) -> EnvironmentCapabilities:
        capabilities = super().capabilities
        if not self._native_no_network:
            return capabilities
        return capabilities.model_copy(
            update={
                "disable_internet": True,
                "dynamic_network_policy": False,
            }
        )

    @property
    def _docker_compose_paths(self) -> list[Path]:
        paths = list(super()._docker_compose_paths)
        if self._legacy_build_overlay is not None:
            paths.append(self._legacy_build_overlay)
        return paths

    async def _legacy_docker_build_main_image(self) -> ExecResult:
        image_name = self._main_image_name
        env = os.environ.copy()
        env["DOCKER_BUILDKIT"] = "0"
        process = await asyncio.create_subprocess_exec(
            "docker",
            "build",
            "-t",
            image_name,
            str(self.environment_dir.resolve()),
            env=env,
            stdin=asyncio.subprocess.DEVNULL,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.STDOUT,
        )
        stdout_bytes, _ = await process.communicate()
        stdout = (stdout_bytes or b"").decode("utf-8", errors="replace")
        if process.returncode != 0:
            raise RuntimeError(
                f"Legacy DOCKER_BUILDKIT=0 build failed for {self.environment_name} "
                f"(exit {process.returncode}): {stdout}"
            )
        if self._legacy_build_compose_dir is not None:
            self._legacy_build_compose_dir.cleanup()
        self._legacy_build_compose_dir = tempfile.TemporaryDirectory()
        overlay = Path(self._legacy_build_compose_dir.name) / "docker-legacy-build.yaml"
        overlay.write_text(
            f"services:\n  main:\n    image: {image_name}\n    pull_policy: never\n",
            encoding="utf-8",
        )
        self._legacy_build_overlay = overlay
        return ExecResult(stdout=stdout, return_code=0)

    async def _run_docker_compose_command(
        self,
        command: list[str],
        check: bool = True,
        timeout_sec: int | None = None,
        stdin_data: bytes | None = None,
        on_output: Any = None,
    ) -> ExecResult:
        effective_command = list(command)
        if (
            self._legacy_build_overlay is not None
            and effective_command
            and effective_command[0] == "up"
            and "--no-build" not in effective_command
        ):
            effective_command = ["up", "--no-build", *effective_command[1:]]
        try:
            return await super()._run_docker_compose_command(
                effective_command,
                check=check,
                timeout_sec=timeout_sec,
                stdin_data=stdin_data,
                on_output=on_output,
            )
        except RuntimeError as exc:
            message = str(exc)
            can_legacy_fallback = (
                command == ["build"]
                and ("libmamba" in message or "Invalid argument" in message)
                and (self.environment_dir / "Dockerfile").is_file()
                and not (self.environment_dir / "docker-compose.yaml").exists()
            )
            if not can_legacy_fallback:
                raise
            return await self._legacy_docker_build_main_image()

    async def exec(self, *args: Any, **kwargs: Any) -> Any:
        result = await super().exec(*args, **kwargs)
        command = (
            kwargs.get("command")
            if "command" in kwargs
            else (args[0] if args else "")
        )
        if (
            not self._preparing_logs_for_host
            and isinstance(command, str)
            and "/logs/verifier" in command
            and not command.lstrip().startswith("chown ")
        ):
            self._preparing_logs_for_host = True
            try:
                await self.prepare_logs_for_host()
            finally:
                self._preparing_logs_for_host = False
        return result

    async def _apply_network_policy(self, network_policy: NetworkPolicy) -> None:
        if self._native_no_network:
            if network_policy.network_mode == NetworkMode.NO_NETWORK:
                return
            raise ValueError(
                "Docker native no-network environments cannot change network policy"
            )
        await super()._apply_network_policy(network_policy)

    async def stop(self, delete: bool) -> None:
        try:
            await super().stop(delete)
        finally:
            if self._native_compose_dir is not None:
                self._native_compose_dir.cleanup()
                self._native_compose_dir = None
            if self._legacy_build_compose_dir is not None:
                self._legacy_build_compose_dir.cleanup()
                self._legacy_build_compose_dir = None
                self._legacy_build_overlay = None
