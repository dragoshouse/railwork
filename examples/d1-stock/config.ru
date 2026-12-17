# frozen_string_literal: true
require "railwork_d1"
require "json"

run(lambda do |env|
  unless env["REQUEST_METHOD"] == "GET" && env["PATH_INFO"] == "/counts"
    next [404, { "content-type" => "application/json" }, ['{"error":"not found"}']]
  end
  db = Railwork::D1.connect("INVENTORY")
  statement = db.prepare("SELECT label, exact_weight FROM stock WHERE id = ?")
  rows = statement.bind(1).all.rows
  [200, { "content-type" => "application/json" }, [JSON.generate({ stock: rows })]]
end)
