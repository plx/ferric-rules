; `(retract *)` retracts every fact, including initial-fact, in assertion
; order, ignores later targets, and lets the actions continue. Fact indices
; keep counting.
(deftemplate t (slot x))
(deffacts d (a 1) (a 2) (t (x 1)))
(deffunction wipe (?which) (retract ?which) (printout t "wiped" crlf))
(deffunction left () (length$ (find-all-facts ((?f a t)) TRUE)))
(defrule first (declare (salience 10))
  ?f <- (a 1)
  =>
  (printout t "result:[" (retract ?f * (progn (printout t "never" crlf) 1)) "]" crlf)
  (printout t "left " (left) " initial " (fact-existp 0) " address " (fact-index ?f) crlf))
(defrule on-initial (initial-fact) => (printout t "unexpected initial" crlf))
(defrule cancelled (a ?x) (t) => (printout t "unexpected " ?x crlf))
(defrule none (declare (salience 5)) (not (a ?)) => (printout t "none left" crlf))
(defrule second (declare (salience 1)) =>
  (assert (a 3))
  (printout t "next index " (do-for-fact ((?f a)) TRUE (fact-index ?f)) crlf)
  (wipe (sym-cat "*"))
  (printout t "left " (left) crlf)
  (assert (a 4) (a 5))
  (do-for-all-facts ((?f a)) TRUE (printout t "visit " (fact-index ?f) crlf) (retract *))
  (printout t "left " (left) crlf))
