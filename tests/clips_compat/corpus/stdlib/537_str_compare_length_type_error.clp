(defrule r
  (length ?n)
  =>
  (printout t before crlf)
  (printout t (str-compare a b ?n) crlf)
  (printout t after crlf))
(deffacts start (length x))
