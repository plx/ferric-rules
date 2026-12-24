(defrule flag-faulty-sensor
  (declare (salience 10))
  (sensor-error ?id)
  =>
  (assert (suppressed ?id)))

(defrule high-temp-alert
  (reading ?id ?temp)
  (test (> ?temp 75))
  (not (suppressed ?id))
  =>
  (assert (alert ?id high-temperature))
  (printout t "Alert on " ?id ": " ?temp "C" crlf))
