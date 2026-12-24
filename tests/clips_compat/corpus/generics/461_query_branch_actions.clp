;; In a query, an `else` without actions is not the same as no `else`, and the
;; actions of a branch are the same in a `progn` unless there is only one.
;; Level: boundary
;; Covers: defmethod, method redefinition, parameter queries, if
(defmethod absent ((?x INTEGER (if (eq ?x 7) then TRUE))) one)
(defmethod absent ((?x INTEGER (if (eq ?x 7) then TRUE else))) two)
(defmethod empty ((?x INTEGER (if (eq ?x 7) then TRUE else))) one)
(defmethod empty ((?x INTEGER (if (eq ?x 7) then TRUE else (progn)))) two)
(defmethod several ((?x INTEGER (if (eq ?x 7) then 1 TRUE))) one)
(defmethod several ((?x INTEGER (if (eq ?x 7) then (progn 1 TRUE)))) two)
(defmethod single ((?x INTEGER (if (eq ?x 7) then TRUE))) one)
(defmethod single ((?x INTEGER (if (eq ?x 7) then (progn TRUE)))) two)
(defrule r =>
  (printout t (absent 7) " " (empty 7) " " (several 7) " " (single 7) crlf)
  (printout t (if FALSE then 1 else) crlf))
