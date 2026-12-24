; A leading variable changes nothing.
(defrule bad
  (r ?x&1&~1)
  =>
  (printout t "bad" crlf))
