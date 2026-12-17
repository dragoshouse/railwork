# frozen_string_literal: true

require "minitest/autorun"
require_relative "../lib/railwork/rack_bridge"

class RackBridgeHttpTest < Minitest::Test
  class Body
    attr_reader :reads, :closed

    def initialize(*chunks)
      @chunks = chunks
      @reads = @closed = 0
    end

    def each
      @chunks.each do |chunk|
        @reads += 1
        raise chunk if chunk.is_a?(Exception)
        yield chunk
      end
    end

    def close
      @closed += 1
    end
  end

  def setup
    @old_app = Railwork::RackBridge.app
    @old_limit = ENV["RAILWORK_MAX_RESPONSE_BODY_BYTES"]
    ENV.delete("RAILWORK_MAX_RESPONSE_BODY_BYTES")
  end

  def teardown
    Railwork::RackBridge.app = @old_app
    ENV["RAILWORK_MAX_RESPONSE_BODY_BYTES"] = @old_limit
  end

  def dispatch(status, body, method: "GET", headers: {})
    Railwork::RackBridge.app = ->(_env) { [status, headers, body] }
    Railwork::RackBridge.dispatch(method, "/", "", [], "")
  end

  def test_no_body_responses_are_not_enumerated_and_are_closed
    [["HEAD", 200], ["GET", 204], ["GET", 205], ["GET", 304]].each do |method, status|
      body = Body.new("discard")
      assert_equal "", dispatch(status, body, method: method)[2]
      assert_equal 0, body.reads
      assert_equal 1, body.closed
    end
  end

  def test_header_policy_and_ordered_cookies
    headers = { "Content-Length" => "10", "Set-Cookie" => ["x=1", "y=2"] }
    _, pairs = dispatch(204, Body.new, headers: headers)
    assert_equal [["set-cookie", "x=1"], ["set-cookie", "y=2"]], pairs
    _, pairs = dispatch(304, Body.new, headers: headers)
    assert_includes pairs, ["content-length", "10"]
  end

  def test_binary_body_and_cleanup
    body = Body.new("\xff".b, "á".encode("UTF-8"))
    assert_equal [255, 195, 161], dispatch(200, body)[2].bytes
    assert_equal 1, body.closed
  end

  def test_response_limit_stops_enumeration_and_closes
    ENV["RAILWORK_MAX_RESPONSE_BODY_BYTES"] = "3"
    body = Body.new("12", "34", "not read")
    assert_equal 502, dispatch(200, body)[0]
    assert_equal 2, body.reads
    assert_equal 1, body.closed
  end

  def test_application_body_exception_closes
    body = Body.new(RuntimeError.new("upstream failed"))
    assert_raises(RuntimeError) { dispatch(200, body) }
    assert_equal 1, body.closed
  end

  def test_malformed_headers_still_close
    body = Body.new("not read")
    assert_raises(NoMethodError) { dispatch(200, body, headers: Object.new) }
    assert_equal 1, body.closed
  end
end
