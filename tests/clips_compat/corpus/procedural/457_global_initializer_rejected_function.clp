;; An initializer cannot call a rejected function, although the branch that
;; rejects it would not run, so the defglobal and its reader are rejected too.
;; Level: interaction
;; Covers: deffunction, defglobal, source-order, compile-time-validation
(deffunction f (?x) (if (> ?x 0) then ok else (missing)))
(defglobal ?*x* = (f 1))
(defrule r => (printout t "x=" ?*x* crlf))
