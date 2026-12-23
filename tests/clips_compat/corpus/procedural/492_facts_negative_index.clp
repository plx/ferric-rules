; `facts` converts a computed FLOAT bound, and a negative one stops the rule.
(defglobal ?*from* = 1.9 ?*to* = 2.9 ?*below* = -1)
(deffacts d (a) (b) (c))
(defrule r (a) =>
  (facts MAIN ?*from* ?*to*)
  (facts 1 3 ?*below*)
  (printout t "unreached" crlf))
