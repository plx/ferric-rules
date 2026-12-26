; The relation of a pattern takes no module qualifier either.
(defrule bad
  (not (MAIN::item ?x))
  =>
  (printout t "bad" crlf))
