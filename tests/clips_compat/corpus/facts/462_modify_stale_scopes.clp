; The address works wherever the rule passes it. Every slot value also appears in the
; source, because CLIPS can free the other values of a retracted fact.
(deftemplate item (slot n))
(deffacts seed (item (n 1)) (item (n 2)))
(deffunction revive (?f ?n) (duplicate ?f (n ?n)))
(defglobal ?*kept* = FALSE)
(defrule run
  (declare (salience 10))
  ?f <- (item (n 1))
  =>
  (bind ?*kept* ?f)
  (retract ?f)
  (printout t "callable " (revive ?f 11) crlf)
  (printout t "global " (modify ?*kept* (n 12)) crlf)
  (do-for-all-facts ((?q item)) (= ?q:n 2)
    (retract ?q)
    (printout t "query " (modify ?q (n 22)) crlf))
  (bind ?all (find-all-facts ((?q item)) TRUE))
  (progn$ (?x ?all) (retract ?x))
  (progn$ (?x ?all) (printout t "listed " (duplicate ?x) crlf)))
(defrule show
  (declare (salience -10))
  (item (n ?n))
  =>
  (printout t "item " ?n crlf))
