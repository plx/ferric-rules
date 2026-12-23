;; A deffunction body cannot name a defglobal that the source defines after it.
;; Level: boundary
;; Covers: deffunction, defglobal, source-order, compile-time-validation
(deffunction scaled (?x) (* ?x ?*late*))
(defglobal ?*late* = 3)
