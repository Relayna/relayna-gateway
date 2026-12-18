ALTER TABLE provider_route_takeovers ADD COLUMN websocket boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT websocket_responses_only CHECK (NOT websocket OR route='/v1/responses');
