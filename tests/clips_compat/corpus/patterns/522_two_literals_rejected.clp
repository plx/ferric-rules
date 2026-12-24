; No value is both 1 and 2.
(defrule bad
  (r 1&2)
  =>
  (printout t "bad" crlf))
