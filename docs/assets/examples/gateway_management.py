"""Relayna Gateway v1.13 management client. Running this file only lists services."""

import json
import os
import re
from http.client import HTTPSConnection, HTTPException
from urllib.parse import urlsplit
from uuid import UUID, uuid4


class ManagementError(Exception):
    def __init__(self, status, request_id, code):
        self.status = status
        self.request_id = request_id
        self.code = code
        super().__init__(f"Gateway status {status}, request {request_id}")


class ManagementClient:
    """Use one credential for this client's lifetime. The caller owns the credential."""

    def __init__(self, control_origin, gateway_app_id, credential):
        origin = urlsplit(control_origin)
        if (
            origin.scheme != "https"
            or not origin.hostname
            or origin.username is not None
            or origin.password is not None
            or origin.path not in ("", "/")
            or origin.query
            or origin.fragment
        ):
            raise ValueError("Expected a trusted HTTPS control origin without a path")
        self.host = origin.hostname
        self.port = origin.port
        self.scope = f"api://{UUID(gateway_app_id)}/.default"
        self.credential = credential

    def request(self, method, path, body=None):
        """Pass a documented path relative to /management/v1. Never log the result."""
        if method not in {"GET", "POST", "PUT", "DELETE"}:
            raise ValueError("Unsupported management API method")
        if not re.fullmatch(r"/(services|projects)(/[a-z0-9-]+)*", path):
            raise ValueError("Expected a management API path")
        request_id = str(uuid4())
        headers = {
            "Accept": "application/json",
            "X-Request-ID": request_id,
            "Authorization": "Bearer " + self.credential.get_token(self.scope).token,
        }
        data = None
        if body is not None:
            headers["Content-Type"] = "application/json"
            data = json.dumps(body, allow_nan=False).encode("utf-8")

        # A new HTTPS connection verifies the server certificate and never follows
        # redirects. A timeout is an unknown outcome, particularly for writes.
        conn = HTTPSConnection(self.host, self.port, timeout=30)
        try:
            conn.request(method, "/management/v1" + path, data, headers)
            response = conn.getresponse()
            raw = response.read()
        except (OSError, HTTPException):
            raise ManagementError(None, request_id, "transport_error") from None
        finally:
            conn.close()

        try:
            result = json.loads(raw)
        except ValueError:
            result = None
        if response.status not in (200, 201) or not isinstance(result, (dict, list)):
            error = result.get("error") if isinstance(result, dict) else None
            code = error.get("code") if isinstance(error, dict) else None
            raise ManagementError(response.status, request_id, code)
        return result


def connect(credential):
    return ManagementClient(
        os.environ["GATEWAY_CONTROL_ORIGIN"],
        os.environ["GATEWAY_APP_ID"],
        credential,
    )


if __name__ == "__main__":
    from azure.identity import ManagedIdentityCredential

    # Omit MI_CLIENT_ID for the system-assigned identity on an Azure host.
    with ManagedIdentityCredential(client_id=os.getenv("MI_CLIENT_ID") or None) as mi:
        services = connect(mi).request("GET", "/services")
        print(f"{len(services)} enabled service(s) visible to this identity")
