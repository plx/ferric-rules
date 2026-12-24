; An ordered fact has no slots: both commands return FALSE, evaluate nothing and change nothing.
(deffunction noisy (?x) (printout t "evaluated " ?x crlf) ?x)
(deffacts d (count 1))
(defrule ordered
  ?f <- (count ?n)
  =>
  (printout t (modify ?f (n (noisy 2))) (duplicate ?f (n (noisy 3))) " f-" (fact-index ?f) crlf)
  (retract ?f)
  (printout t (modify ?f (n (noisy 4))) (duplicate ?f) crlf))
