"""Check the downloadable client offline, without an Azure identity or tenant."""

import importlib.util
import json
from pathlib import Path
import unittest
from unittest.mock import Mock, patch
from uuid import UUID, uuid4


CLIENT = Path(__file__).resolve().parents[2] / "docs/assets/examples/gateway_management.py"
spec = importlib.util.spec_from_file_location("gateway_management", CLIENT)
gateway = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gateway)


class ManagementClientTests(unittest.TestCase):
    def setUp(self):
        self.app = str(uuid4())
        self.credential = Mock()
        self.credential.get_token.return_value.token = str(uuid4())
        self.client = gateway.ManagementClient(
            "https://control.example.invalid:8443/", self.app, self.credential
        )
        connection = patch.object(gateway, "HTTPSConnection")
        self.connect = connection.start()
        self.addCleanup(connection.stop)
        self.conn = self.connect.return_value
        self.response = self.conn.getresponse.return_value

    def test_requests_gateway_audience_and_one_time_response(self):
        key_path = f"/projects/{uuid4()}/keys"
        body = {"name": "worker", "expires_in_seconds": 3600}
        result = {"key": {"id": str(uuid4())}, "raw_key": str(uuid4())}
        self.response.status = 201
        self.response.read.return_value = json.dumps(result).encode()
        self.assertEqual(self.client.request("POST", key_path, body), result)
        self.credential.get_token.assert_called_once_with(f"api://{self.app}/.default")
        self.connect.assert_called_once_with("control.example.invalid", 8443, timeout=30)
        method, path, data, headers = self.conn.request.call_args.args
        self.assertEqual((method, path), ("POST", "/management/v1" + key_path))
        self.assertEqual(json.loads(data), body)
        self.assertEqual(headers["Content-Type"], "application/json")
        self.assertEqual(headers["Authorization"], "Bearer " + self.credential.get_token.return_value.token)
        self.assertEqual(UUID(headers["X-Request-ID"]).version, 4)
        self.conn.close.assert_called_once()

    def test_rejects_untrusted_origins_and_paths_before_requesting_tokens(self):
        for origin in ("http://host", "https://user@host", "https://host/path", "https://host?q", "https://host#part"):
            with self.subTest(origin=origin), self.assertRaises(ValueError):
                gateway.ManagementClient(origin, self.app, self.credential)
        for path in ("/services-other", "/projects/../admin", "/projects//keys", "/services/%2F", "/services?a=1"):
            with self.subTest(path=path), self.assertRaises(ValueError):
                self.client.request("GET", path)
        with self.assertRaises(ValueError):
            self.client.request("TRACE", "/projects")
        self.credential.get_token.assert_not_called()
        self.connect.assert_not_called()

    def test_no_redirect_or_automatic_retry_and_safe_errors(self):
        private = str(uuid4())
        for status, body, code in (
            (307, private, None),
            (403, json.dumps({"error": {"code": "forbidden", "message": private}}), "forbidden"),
            (502, private, None),
            (200, private, None),
        ):
            with self.subTest(status=status):
                self.conn.reset_mock()
                self.response.status = status
                self.response.read.return_value = body.encode()
                with self.assertRaises(gateway.ManagementError) as caught:
                    self.client.request("POST", "/services/orders/keys", {"expires_in_seconds": 60})
                self.assertEqual((caught.exception.status, caught.exception.code), (status, code))
                self.assertEqual(caught.exception.request_id, self.conn.request.call_args.args[3]["X-Request-ID"])
                self.assertNotIn(private, str(caught.exception))
                self.conn.request.assert_called_once()
                self.conn.close.assert_called_once()

    def test_unknown_write_outcome_is_reported_once(self):
        self.conn.getresponse.side_effect = TimeoutError()
        with self.assertRaises(gateway.ManagementError) as caught:
            self.client.request("POST", "/projects", {"name": "customer"})
        self.assertIsNone(caught.exception.status)
        self.assertEqual(caught.exception.code, "transport_error")
        self.conn.request.assert_called_once()
        self.conn.close.assert_called_once()
